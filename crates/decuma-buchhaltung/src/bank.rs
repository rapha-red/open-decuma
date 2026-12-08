//! Books 2, bank import (issue #115, ADR 0027): the Bankkonto of a Betrieb, mapping profiles for
//! CSV files, and the Einlieferung of bank statement lines, by file (camt.053.001.08, MT940, CSV)
//! or through the API, with known-line skipping and the balance continuity check. A Bankumsatz
//! shows that money moved, never why; linking it to what it pays is the Abgleich (later block).

use base64::Engine;
use chrono::{Datelike, NaiveDate};
use decuma_belege::Ablage;
use decuma_commands::liste::Spalten;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

use crate::bankformat::{self, Auszug, Line, Profil, Saldo};
use crate::eingang::{Belegart, Feld, Felder, Leer, Zustand, belegdaten_schreiben};
use crate::journal::{neuer_beleg, plan};
use crate::{DE, betrieb, internal, json, not_found, sha256, validation};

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

use decuma_commands::konflikt;

/// Upper case without spaces; two letters, two characters, then 11 to 30 letters or digits.
/// ponytail: the form only, no check digits; a mistyped IBAN surfaces as a file of another account.
fn iban(s: &str) -> Result<String, Error> {
    let i: String = s
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    let ok = i.is_ascii()
        && (15..=34).contains(&i.len())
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

/// Upper case without spaces, two letters, two check digits, 11 to 30 letters or digits, and the
/// ISO 7064 check (mod 97 = 1).
pub fn iban_gueltig(s: &str, wessen: &str) -> Result<String, Error> {
    let i: String = s
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    // ASCII first: the slices below are by byte.
    let form = i.is_ascii()
        && (15..=34).contains(&i.len())
        && i[..2].bytes().all(|c| c.is_ascii_uppercase())
        && i.bytes().all(|c| c.is_ascii_alphanumeric());
    let pruefung = form
        && i[4..].bytes().chain(i[..4].bytes()).fold(0u32, |r, c| {
            let v = if c.is_ascii_digit() {
                (c - b'0') as u32
            } else {
                (c - b'A') as u32 + 10
            };
            if v >= 10 { (r * 100 + v) % 97 } else { (r * 10 + v) % 97 }
        }) == 1;
    if !pruefung {
        return Err(
            Error::new(Code::Validation, format!("{wessen}: {s:?} is no valid IBAN"))
                .de(format!("{wessen}: {s:?} ist keine gültige IBAN."))
                .next("Enter the IBAN as the bank states it.")
                .next_de("IBAN so eintragen, wie die Bank sie nennt"),
        );
    }
    Ok(i)
}

/// A BIC: 8 or 11 ASCII letters and digits, upper case.
pub fn bic_gueltig(s: &str) -> Result<String, Error> {
    let b = s.trim().to_uppercase();
    if ![8, 11].contains(&b.len()) || !b.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Err(validation(
            format!("{s:?} is no BIC of 8 or 11 letters and digits"),
            format!("{s:?} ist keine BIC aus 8 oder 11 Buchstaben und Ziffern."),
        ));
    }
    Ok(b)
}

// ---------- Bankkonto ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bankkonto {
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Uuid,
    pub betrieb_id: Uuid,
    pub name: String,
    pub iban: String,
    /// The Konto of the Kontenplan it posts to.
    pub konto: String,
    /// The balance at the start of `eroeffnet_am`.
    #[serde(rename = "opening_balance", alias = "anfangssaldo")]
    pub anfangssaldo: Betrag,
    #[serde(rename = "opened_on", alias = "eroeffnet_am")]
    pub eroeffnet_am: NaiveDate,
    /// The mapping profile remembered for CSV files.
    #[serde(rename = "profile_id")]
    pub profil_id: Option<Uuid>,
    #[serde(rename = "closed_on", alias = "geschlossen_am")]
    pub geschlossen_am: Option<NaiveDate>,
    /// After the last Bankumsatz held (its booking day), else the opening balance.
    pub saldo: Saldo,
    /// Imports without a balance check (warning `saldo_nicht_geprueft`) until their closing balance
    /// is entered (bank_import.check_balance).
    #[serde(rename = "balance_not_checked", alias = "saldo_nicht_geprueft")]
    pub saldo_nicht_geprueft: Vec<OffeneSaldenpruefung>,
    // Internal: kb umsatzsteuer/waehrungsumrechnung.md, "Bankkonto in fremder Währung"
    /// The currency the account is kept in (ISO 4217); balances and lines in it, each line also in
    /// euro.
    #[serde(rename = "currency", alias = "waehrung")]
    pub waehrung: String,
    /// An account in another currency: the euro value of the opening balance.
    pub anfangssaldo_eur: Option<Betrag>,
    /// An account in another currency: the euro sum of the opening balance and the lines held.
    pub euro_saldo: Option<Betrag>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct OffeneSaldenpruefung {
    #[serde(rename = "delivery_id")]
    pub einlieferung_id: Uuid,
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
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
    String,
    Option<Betrag>,
);

const KONTO_SQL: &str = "select id, betrieb_id, name, iban, konto, anfangssaldo, eroeffnet_am, profil_id, geschlossen_am, waehrung, anfangssaldo_eur from bankkonto";

pub(crate) async fn bankkonto(ctx: &mut Ctx, id: Uuid) -> Result<Bankkonto, Error> {
    let r: Option<KontoRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{KONTO_SQL} where id = $1")))
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    let r = r.ok_or_else(|| not_found("Bankkonto", "Dieses Bankkonto"))?;
    voll(ctx, r).await
}

/// The lines of open Rückfragen `buchungstag_fehlt` of a Bankkonto: they count in its balance and
/// in the continuity checks at once, on the day of their statement's closing balance; only their
/// booking day and Buchung wait.
async fn wartend(ctx: &mut Ctx, bankkonto: Uuid) -> Result<Vec<Gehalten>, Error> {
    let bezuege: Vec<(String, serde_json::Value, String)> = sqlx::query_as(
        "select art, bezug, zustand from rueckfrage where art in ('buchungstag_fehlt', 'anfangsdatum_fehlt', 'bankumsaetze_vorgelegt')
            and (zustand = 'offen' or art = 'bankumsaetze_vorgelegt' and zustand = 'beantwortet') and bezug->>'bankkonto_id' = $1",
    )
    .bind(bankkonto.to_string())
    .fetch_all(ctx.db())
    .await?;
    let mut out = vec![];
    for (art, b, zustand) in bezuege {
        if art == "bankumsaetze_vorgelegt" {
            // Held back for the person, or answered as the same line: known again by bank reference or
            // identity (rank 1), so a daily overlap does not ask twice; neither counted nor paired (ADR
            // 0060). A stored line held back by the repair is held as that Bankumsatz already.
            // ponytail: rank 1 only; a held-back line equal to another held-back one of its day is asked again.
            // ponytail: every answered question of the Bankkonto is read per import; bound it by day once they are many.
            let zeilen: Vec<VorgelegteZeile> = serde_json::from_value(b["zeilen"].clone()).map_err(internal)?;
            let offen = zustand == "offen";
            out.extend(zeilen.into_iter().filter_map(|z| {
                if z.bank_transaction_id.is_some() || !offen && z.uebernommen != Some(false) {
                    return None;
                }
                let tag = z.buchungstag?;
                Some(Gehalten {
                    buchungstag: tag,
                    betrag: z.betrag,
                    line_id: line_id(tag, z.betrag, &z.verwendungszweck, 1),
                    bankreferenz: z.bankreferenz,
                    offen: true,
                    ..Default::default()
                })
            }));
            continue;
        }
        let bis: NaiveDate = b["bis"]
            .as_str()
            .and_then(|x| x.parse().ok())
            .ok_or_else(|| internal("bezug without bis"))?;
        let zeilen: Vec<VorgelegteZeile> = serde_json::from_value(b["zeilen"].clone()).map_err(internal)?;
        out.extend(zeilen.into_iter().map(|z| Gehalten {
            buchungstag: bis,
            betrag: z.betrag,
            line_id: vec![],
            bankreferenz: z.bankreferenz,
            text: z.verwendungszweck,
            aus_datei: true,
            ..Default::default()
        }));
    }
    Ok(out)
}

async fn voll(
    ctx: &mut Ctx,
    (
        id,
        betrieb_id,
        name,
        iban,
        konto,
        anfangssaldo,
        eroeffnet_am,
        profil_id,
        geschlossen_am,
        waehrung,
        anfangssaldo_eur,
    ): KontoRow,
) -> Result<Bankkonto, Error> {
    let (summe, letzter, summe_eur): (Option<Betrag>, Option<NaiveDate>, Option<Betrag>) = sqlx::query_as(
        "select sum(coalesce(betrag_waehrung, betrag)), max(buchungstag), sum(betrag) from bankumsatz where bankkonto_id = $1",
    )
    .bind(id)
    .fetch_one(ctx.db())
    .await?;
    let warten = wartend(ctx, id).await?;
    let offen: Vec<(Uuid, Option<NaiveDate>, Option<NaiveDate>)> = sqlx::query_as(
        "select (e->>'einlieferung_id')::uuid, (e->>'von')::date, (e->>'bis')::date
         from bankkonto, jsonb_array_elements(saldo_offen) e where id = $1",
    )
    .bind(id)
    .fetch_all(ctx.db())
    .await?;
    Ok(Bankkonto {
        saldo_nicht_geprueft: offen
            .into_iter()
            .map(|(einlieferung_id, von, bis)| OffeneSaldenpruefung {
                einlieferung_id,
                von,
                bis,
            })
            .collect(),
        bankkonto_id: id,
        betrieb_id,
        name,
        iban,
        konto,
        anfangssaldo,
        eroeffnet_am,
        profil_id,
        geschlossen_am,
        euro_saldo: (waehrung != "EUR").then(|| anfangssaldo_eur.unwrap_or_default() + summe_eur.unwrap_or_default()),
        waehrung,
        anfangssaldo_eur,
        saldo: Saldo {
            betrag: anfangssaldo
                + summe.unwrap_or_default()
                + warten.iter().filter(|g| !g.offen).map(|g| g.betrag).sum::<Betrag>(),
            datum: letzter
                .max(warten.iter().filter(|g| !g.offen).map(|g| g.buchungstag).max())
                .unwrap_or(eroeffnet_am),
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
        .next("Name the Konto of the bank balance (Guthaben bei Kreditinstituten, chart_of_accounts.get).")
        .next_de("Nenne das Konto des Bankguthabens (Guthaben bei Kreditinstituten, chart_of_accounts.get)."));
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
    #[serde(rename = "opening_balance", alias = "anfangssaldo")]
    pub anfangssaldo: Betrag,
    /// The first day Decuma holds the statements of this account for: Bankumsätze start on it and
    /// none before it can be imported. Not the day the bank opened the account; when the books start
    /// mid-year, the day of the first statement line kept here.
    #[serde(rename = "opened_on", alias = "eroeffnet_am")]
    pub eroeffnet_am: NaiveDate,
    /// The currency the account is kept in (ISO 4217), default EUR.
    #[serde(default)]
    #[serde(rename = "currency", alias = "waehrung")]
    pub waehrung: Option<String>,
    /// An account in another currency with an opening balance: its euro value (as booked on the
    /// Konto at the opening).
    #[serde(default)]
    pub anfangssaldo_eur: Option<Betrag>,
}

pub struct BankkontoAnlegen;

impl Command for BankkontoAnlegen {
    const NAME: &'static str = "bank_account.create";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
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
        let waehrung = p.waehrung.clone().unwrap_or_else(|| "EUR".into());
        crate::waehrung::waehrung_pruefen(&waehrung)?;
        let anfang_eur = match (waehrung.as_str(), p.anfangssaldo_eur) {
            ("EUR", _) => None,
            (_, Some(e)) => Some(e.round_dp(2)),
            (_, None) if p.anfangssaldo.is_zero() => Some(Betrag::ZERO),
            (w, None) => {
                return Err(validation(
                    format!("an account in {w} with an opening balance needs its euro value"),
                    format!("Ein Konto in {w} mit Anfangssaldo braucht dessen Euro-Wert."),
                )
                .next("Give anfangssaldo_eur: the euro value of the opening balance as booked.")
                .next_de("Gib den Euro-Wert des Anfangssaldos an, wie er gebucht ist."));
            }
        };
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into bankkonto (mandant_id, id, betrieb_id, name, iban, konto, anfangssaldo, eroeffnet_am, angelegt_am, geaendert_am, waehrung, anfangssaldo_eur)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9, $10, $11)",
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
        .bind(&waehrung)
        .bind(anfang_eur)
        .execute(ctx.db())
        .await?;
        eroeffnung_pruefen(ctx, b, id).await?;
        bankkonto(ctx, id).await
    }
}

/// The answers of the Rückfrage how the books of a Bankkonto start (ja-wechsel-015): asked when its
/// opening balance is not booked, for a Bilanz, unless the Konto opens on 1 January.
pub fn anfangssaldo_frage(differenz: Betrag, eroeffnet_am: NaiveDate, bilanz: bool) -> Option<[&'static str; 3]> {
    (!differenz.is_zero() && bilanz && eroeffnet_am.ordinal() != 1).then_some([
        "konto_neu",
        "jahr_ab_beginn",
        "salden_uebernehmen",
    ])
}

/// "Das Konto ist neu" holds only for an opening balance of 0,00 (ja-wechsel-017 nr 1, 2).
pub fn konto_neu_zulaessig(differenz: Betrag) -> bool {
    differenz.is_zero()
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
        let (de, en) = (Sprache::De, Sprache::En);
        ctx.warn(
            "opening_balance_not_posted",
            &format!(
                "The opening balance {} is not booked: Konto {konto} stands at {} before {}, {} apart from the bank. Until the opening values of the books are taken over (eroeffnungsbilanz.post at the founding, migration.set_balances when the books start elsewhere), the Konto differs from the bank balance by this amount.",
                en.eur(anfangssaldo), en.eur(gebucht), en.tag(eroeffnet_am), en.eur(differenz)
            ),
            &format!(
                "Der Anfangssaldo {} ist nicht gebucht: Konto {konto} steht vor dem {} bei {}, {} Abstand zur Bank. Bis die Eröffnungswerte der Bücher übernommen sind, weicht das Konto um diesen Betrag vom Banksaldo ab.",
                de.eur(anfangssaldo), de.tag(eroeffnet_am), de.eur(gebucht), de.eur(differenz)
            ),
        );
        // ja-wechsel-015: nothing is booked on its own; a Bilanz asks how the books start (kb
        // jahresabschluss/jahreswechsel-eroeffnung-und-festschreibung.md, "Einstieg während des
        // Geschäftsjahrs: Anfangssaldo eines Bankkontos", Folgen für die Software). A Mandant with
        // Einnahmenüberschussrechnung keeps the warning only, and so does a Bankkonto opened on
        // 1 January (its opening value comes with the Eröffnungsbuchungen of the year).
        // ponytail: calendar year; use the Wirtschaftsjahr once a Bankkonto knows it.
        if anfangssaldo_frage(differenz, eroeffnet_am, bilanz(ctx, eroeffnet_am).await?).is_some() {
            let v = crate::eingang::vorgang_anlegen(ctx, betrieb).await?;
            crate::eingang::rueckfrage_anlegen(
                ctx,
                v,
                "anfangssaldo",
                &["konto_neu", "jahr_ab_beginn", "salden_uebernehmen"],
                serde_json::json!({
                    "bankkonto_id": id, "konto": konto, "differenz": differenz,
                    "frage_de": format!("Wie beginnen die Bücher für Konto {konto}? Der Anfangssaldo {} am {} ist nicht gebucht.", de.eur(anfangssaldo), de.tag(eroeffnet_am)),
                    "frage_en": format!("How do the books start for Konto {konto}? The opening balance {} on {} is not booked.", en.eur(anfangssaldo), en.tag(eroeffnet_am)),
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
            "konto_shared",
            &format!("Konto {konto} is also the Konto of the Bankkonto {namen}. Its balance can therefore no longer be compared with one statement. If you like: create an own Konto for each Bankkonto and assign it to this Bankkonto."),
            &format!("Konto {konto} ist auch das Konto des Bankkontos {namen}. Sein Saldo lässt sich deshalb nicht mehr mit einem einzelnen Kontoauszug vergleichen. Wenn du möchtest: eigenes Konto je Bankkonto anlegen und diesem Bankkonto zuordnen."),
        );
    }
    Ok(())
}

/// Whether the Mandant draws up a Bilanz on `tag`.
async fn bilanz(ctx: &mut Ctx, tag: NaiveDate) -> Result<bool, Error> {
    Ok(decuma_mandant::mandant::gewinnermittlung(ctx, tag).await?
        == Some(decuma_mandant::mandant::Gewinnermittlung::Bilanz))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BankkontoAenderung {
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Uuid,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub iban: Option<String>,
    #[serde(default)]
    pub konto: Option<String>,
    #[serde(default)]
    #[serde(rename = "profile_id")]
    pub profil_id: Option<Uuid>,
    /// Only while no Bankumsatz exists.
    #[serde(default)]
    #[serde(rename = "opening_balance", alias = "anfangssaldo")]
    pub anfangssaldo: Option<Betrag>,
    /// Only while no Bankumsatz exists.
    #[serde(default)]
    #[serde(rename = "opened_on", alias = "eroeffnet_am")]
    pub eroeffnet_am: Option<NaiveDate>,
}

pub struct BankkontoAendern;

impl Command for BankkontoAendern {
    const NAME: &'static str = "bank_account.update";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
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
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Uuid,
    #[serde(rename = "closed_on", alias = "geschlossen_am")]
    pub geschlossen_am: NaiveDate,
}

pub struct BankkontoSchliessen;

impl Command for BankkontoSchliessen {
    const NAME: &'static str = "bank_account.close";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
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
#[schemars(rename = "BankWeg")]
pub struct Weg {
    /// datei_import or api.
    pub code: String,
    pub text: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bankkonten {
    #[serde(rename = "bank_accounts")]
    pub bankkonten: Vec<Bankkonto>,
    /// The ways bank data arrives in this build; nothing else is offered.
    pub wege: Vec<Weg>,
}

pub struct BankkontoListe;

impl Command for BankkontoListe {
    const NAME: &'static str = "bank_account.list";
    const DESCRIPTION: &'static str = "The Bankkonten of the Mandant with their balance (the main account, on the bank Konto of the Kontenplan, first), and the ways bank data arrives in this build (file import, API).";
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
        // The main account first (the one on the bank Konto of the Kontenplan), so a screen that
        // preselects the first one pays from it, not from a Tagesgeld account.
        let betriebe: std::collections::BTreeSet<Uuid> = bankkonten.iter().map(|k| k.betrieb_id).collect();
        let mut haupt = std::collections::HashMap::new();
        for b in betriebe {
            let konto = plan(ctx, b, ctx.heute(), false)
                .await
                .and_then(|p| p.konto_der_rolle("bank"))
                .ok();
            haupt.insert(b, konto);
        }
        bankkonten.sort_by_key(|k| haupt[&k.betrieb_id].as_deref() != Some(k.konto.as_str()));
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
    #[serde(rename = "profile_id")]
    pub profil_id: Uuid,
    pub name: String,
    /// The example profile shipped with the build; copied, never changed.
    #[serde(rename = "example")]
    pub beispiel: bool,
    #[serde(rename = "profile")]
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
    const NAME: &'static str = "bank_profile.list";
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
    #[serde(rename = "profile")]
    pub profil: Profil,
}

pub struct BankprofilAnlegen;

impl Command for BankprofilAnlegen {
    const NAME: &'static str = "bank_profile.create";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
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
    #[serde(rename = "profile_id")]
    pub profil_id: Uuid,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    #[serde(rename = "profile")]
    pub profil: Option<Profil>,
}

pub struct BankprofilAendern;

impl Command for BankprofilAendern {
    const NAME: &'static str = "bank_profile.update";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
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
            .next("Copy it (bank_profile.create with its data) and change the copy.")
            .next_de("Kopiere es in ein neues Profil und ändere die Kopie."));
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

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfilId {
    #[serde(rename = "profile_id")]
    pub profil_id: Uuid,
}

pub struct BankprofilEntfernen;

impl Command for BankprofilEntfernen {
    const NAME: &'static str = "bank_profile.delete";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Remove a saved mapping profile; a Bankkonto that remembered it forgets it, and its next CSV file is recognised afresh.";
    type Payload = ProfilId;
    type Output = ProfilId;
    async fn handle(p: ProfilId, ctx: &mut Ctx) -> Result<ProfilId, Error> {
        mit_betrieb(ctx).await?;
        if p.profil_id == BEISPIEL_ID {
            return Err(konflikt(
                "the example profile is not removed",
                "Das Beispielprofil wird nicht entfernt.",
            ));
        }
        profil(ctx, p.profil_id).await?;
        sqlx::query("update bankkonto set profil_id = null, geaendert_am = $2 where profil_id = $1")
            .bind(p.profil_id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        sqlx::query("delete from bankprofil where id = $1")
            .bind(p.profil_id)
            .execute(ctx.db())
            .await?;
        Ok(p)
    }
}

/// The saved profile that reads this file: the one the Bankkonto remembers first, then the
/// Mandant's own and the example profile, each only by its headings (a profile without a header
/// row only when the Bankkonto remembers it).
async fn gespeichert(ctx: &mut Ctx, k: &Bankkonto, bytes: &[u8]) -> Result<Option<Bankprofil>, Error> {
    let mut ids: Vec<Uuid> = k.profil_id.into_iter().collect();
    let eigene: Vec<Uuid> = sqlx::query_scalar("select id from bankprofil order by name, id")
        .fetch_all(ctx.db())
        .await?;
    ids.extend(
        eigene
            .into_iter()
            .chain([BEISPIEL_ID])
            .filter(|i| Some(*i) != k.profil_id),
    );
    for id in ids {
        let Ok(b) = profil(ctx, id).await else { continue };
        if (b.profil.ueberschriften.is_some() || Some(id) == k.profil_id) && bankformat::passt(bytes, &b.profil) {
            return Ok(Some(b));
        }
    }
    Ok(None)
}

/// A file decoded from the base64 of a payload, within the size limit.
fn datei_bytes(ctx: &Ctx, inhalt: &str) -> Result<Vec<u8>, Error> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(inhalt.as_bytes())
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
    Ok(bytes)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ErkennungAnfrage {
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Uuid,
    /// The CSV file, base64.
    #[schemars(extend("contentEncoding" = "base64"))]
    #[serde(rename = "content")]
    pub inhalt: String,
    #[serde(default)]
    pub answers: bankformat::Antworten,
}

/// How a CSV file's columns are read: by a saved profile, or by one proposed from the file.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Spaltenerkennung {
    /// The saved profile that reads the file; none: the profile is proposed from the file and
    /// saved with the first import.
    #[serde(rename = "profile_id")]
    pub profil_id: Option<Uuid>,
    #[serde(rename = "profile_name")]
    pub profil_name: Option<String>,
    #[serde(flatten)]
    pub erkennung: bankformat::Erkennung,
}

/// The saved profile that reads the file, else the proposal with the answers applied.
async fn spalten_erkennen(
    ctx: &mut Ctx,
    k: &Bankkonto,
    bytes: &[u8],
    antworten: &bankformat::Antworten,
) -> Result<Spaltenerkennung, Error> {
    if antworten.is_empty()
        && let Some(b) = gespeichert(ctx, k, bytes).await?
    {
        let e = bankformat::erkennen(bytes, antworten).ok();
        return Ok(Spaltenerkennung {
            profil_id: Some(b.profil_id),
            profil_name: Some(b.name),
            erkennung: bankformat::Erkennung {
                spalten: b.profil.ueberschriften.clone().unwrap_or_default(),
                beispiel: e.map(|e| e.beispiel).unwrap_or_default(),
                fragen: vec![],
                profil: b.profil,
            },
        });
    }
    Ok(Spaltenerkennung {
        profil_id: None,
        profil_name: None,
        erkennung: bankformat::erkennen(bytes, antworten)?,
    })
}

/// A question of a recognition in words: the field and its candidate columns, or the date formats.
fn frage_text(q: &bankformat::Frage) -> (String, String) {
    match q {
        bankformat::Frage::Column { field, columns } => {
            let de = match field {
                bankformat::Feld::PostingDate => "Buchungstag",
                bankformat::Feld::ValueDate => "Valuta",
                bankformat::Feld::Amount => "Betrag",
                bankformat::Feld::Saldo => "Saldo",
                bankformat::Feld::Name => "Name",
                bankformat::Feld::Iban => "IBAN",
                bankformat::Feld::RemittanceInfo => "Verwendungszweck",
            };
            let n = columns.iter().map(usize::to_string).collect::<Vec<_>>();
            let en_field = serde_json::to_value(field)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default();
            (
                format!("{en_field} is in column {}", n.join(" or ")),
                format!("{de} steht in Spalte {}.", n.join(" oder ")),
            )
        }
        bankformat::Frage::DateFormat { formats } => {
            let f = formats
                .iter()
                .map(|f| {
                    serde_json::to_value(f)
                        .ok()
                        .and_then(|v| v.as_str().map(String::from))
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>();
            (
                format!("the date format is {}", f.join(" or ")),
                format!("Das Datumsformat ist {}.", f.join(" oder ")),
            )
        }
    }
}

pub struct BankdateiErkennen;

impl Command for BankdateiErkennen {
    const NAME: &'static str = "bank_file.recognize";
    const DESCRIPTION: &'static str = "Recognise the columns of a CSV bank file before its import: the saved profile that reads it, else a profile proposed from its headings and values with a question for each column it is unsure of. Answers go to bank_file.import as answers.";
    const KIND: Kind = Kind::Query;
    type Payload = ErkennungAnfrage;
    type Output = Spaltenerkennung;
    async fn handle(p: ErkennungAnfrage, ctx: &mut Ctx) -> Result<Spaltenerkennung, Error> {
        mit_betrieb(ctx).await?;
        let k = bankkonto(ctx, p.bankkonto_id).await?;
        let bytes = datei_bytes(ctx, &p.inhalt)?;
        spalten_erkennen(ctx, &k, &bytes, &p.answers).await
    }
}

// ---------- Einlieferung of lines ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Import {
    #[serde(rename = "delivery_id")]
    pub einlieferung_id: Uuid,
    pub beleg_id: Uuid,
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Uuid,
    /// camt.053.001.08, mt940, csv or api.
    pub format: String,
    #[serde(rename = "rows_new", alias = "zeilen_neu")]
    pub zeilen_neu: usize,
    #[serde(rename = "rows_known", alias = "zeilen_bekannt")]
    pub zeilen_bekannt: usize,
    /// Lines held back for a decision (Rückfrage `bankumsaetze_vorgelegt`): neither booked nor counted.
    #[serde(rename = "rows_presented", alias = "zeilen_vorgelegt")]
    pub zeilen_vorgelegt: usize,
    /// Of `rows_known`: fetched lines without bank reference paired with held lines by booking day,
    /// amount and counterparty; no Rückfrage.
    #[serde(rename = "rows_paired")]
    pub zeilen_gepaart: usize,
    /// As the file states it; none for a file without balances (Rückfrage `saldo_nicht_geprueft`).
    #[serde(rename = "opening_balance", alias = "anfangssaldo")]
    pub anfangssaldo: Option<Saldo>,
    /// As the file states it.
    #[serde(rename = "closing_balance", alias = "endsaldo")]
    pub endsaldo: Option<Saldo>,
    /// The Bankkonto after the import.
    pub saldo: Saldo,
    #[serde(rename = "bank_transaction_ids", alias = "umsatz_ids")]
    pub umsatz_ids: Vec<Uuid>,
    /// The Rückfragen the import opened.
    #[serde(rename = "question_ids")]
    pub rueckfrage_ids: Vec<Uuid>,
}

fn zwei(b: Betrag) -> Betrag {
    let mut b = b;
    b.rescale(2);
    b
}

/// The reference text as the identity reads it (ADR 0060): case folded, whitespace runs and the
/// wrap separator "; " collapsed to one space, trimmed; the same payment wrapped differently by two
/// sources reads the same. `decuma migrate` recomputes stored lines with it (`recompute_line_ids`).
pub fn normalisiert(text: &str) -> String {
    let eng = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    eng(&eng(&text.to_lowercase()).replace("; ", " "))
}

/// The SHA-256 of booking day, amount, normalised reference text and rank.
fn line_id(tag: NaiveDate, betrag: Betrag, text: &str, rang: u32) -> Vec<u8> {
    sha256(format!("{tag}|{}|{}|{rang}", zwei(betrag), normalisiert(text)).as_bytes())
}

/// The identity of each line: booking day, amount, normalised reference text and its rank among
/// the identical lines of that day in the file (the "position" of the ticket, counted per day so
/// that overlapping statements match; ADR 0027, 0060).
pub fn line_ids(zeilen: &[Line]) -> Vec<Vec<u8>> {
    let mut gesehen: std::collections::HashMap<(NaiveDate, Betrag, String), u32> = Default::default();
    zeilen
        .iter()
        .map(|z| {
            let rang = gesehen
                .entry((z.buchungstag, zwei(z.betrag), normalisiert(&z.verwendungszweck)))
                .or_insert(0);
            *rang += 1;
            line_id(z.buchungstag, z.betrag, &z.verwendungszweck, *rang)
        })
        .collect()
}

/// Data step of `decuma migrate` (ADR 0060): recomputes the identity of every stored line with
/// [`line_ids`]' rule, one transaction per Mandant as the owner (forced row-level security), the
/// rank counted anew per Bankkonto, day, amount and normalised text in the order the lines came in.
/// Idempotent: a line whose identity holds is not written. A collision fails the transaction at the
/// unique key (bankkonto_id, kennung), loudly. Lines that only differ in case, spacing or wrapping and came by
/// different deliveries were probably read twice before this rule: each such pair gets one Rückfrage
/// `bankumsatz_doppelt` (once, never for a line kept by decide_held_back) for a person to check. Returns the number of Rückfragen opened.
// ponytail: reads every line of a Mandant on each migrate; a done-marker when tables grow large.
pub async fn recompute_line_ids(owner: &sqlx::PgPool) -> Result<usize, String> {
    let mandanten: Vec<Uuid> = sqlx::query_scalar("select id from mandant_verzeichnis order by id")
        .fetch_all(owner)
        .await
        .map_err(|e| e.to_string())?;
    let mut geoeffnet = 0;
    for m in mandanten {
        geoeffnet += recompute_line_ids_for(owner, m)
            .await
            .map_err(|e| format!("Mandant {m}: {e}"))?;
    }
    Ok(geoeffnet)
}

async fn recompute_line_ids_for(owner: &sqlx::PgPool, m: Uuid) -> Result<usize, sqlx::Error> {
    type Row = (
        Uuid,
        Uuid,
        NaiveDate,
        Betrag,
        String,
        Vec<u8>,
        Uuid,
        Option<String>,
        Uuid,
    );
    let mut geoeffnet = 0;
    {
        let mut tx = owner.begin().await?;
        sqlx::query("select set_config('decuma.mandant_id', $1, true)")
            .bind(m.to_string())
            .execute(&mut *tx)
            .await?;
        let zeilen: Vec<Row> = sqlx::query_as(
            "select u.id, u.bankkonto_id, u.buchungstag, coalesce(u.betrag_waehrung, u.betrag), u.verwendungszweck,
                    u.kennung, u.einlieferung_id, u.name, k.betrieb_id
               from bankumsatz u join einlieferung e on e.id = u.einlieferung_id join bankkonto k on k.id = u.bankkonto_id
              order by e.eingegangen_am, u.position, u.id",
        )
        .fetch_all(&mut *tx)
        .await?;
        let mut gruppen: std::collections::HashMap<(Uuid, NaiveDate, Betrag, String), Vec<usize>> = Default::default();
        for (i, z) in zeilen.iter().enumerate() {
            gruppen
                .entry((z.1, z.2, zwei(z.3), normalisiert(&z.4)))
                .or_default()
                .push(i);
        }
        let mut neu: Vec<(Uuid, Vec<u8>)> = vec![];
        let mut doppelt: Vec<(usize, usize)> = vec![];
        for stellen in gruppen.values() {
            let erste = &zeilen[stellen[0]];
            for (r, &i) in stellen.iter().enumerate() {
                let z = &zeilen[i];
                let k = line_id(z.2, z.3, &z.4, r as u32 + 1);
                if k != z.5 {
                    neu.push((z.0, k));
                }
                if r > 0 && z.4 != erste.4 && z.6 != erste.6 {
                    doppelt.push((stellen[0], i));
                }
            }
        }
        if !neu.is_empty() {
            sqlx::query("alter table bankumsatz disable trigger insert_only")
                .execute(&mut *tx)
                .await?;
            // A unique placeholder first, so that ranks can trade places.
            for (id, _) in &neu {
                sqlx::query("update bankumsatz set kennung = $2 where id = $1")
                    .bind(id)
                    .bind(sha256(id.as_bytes()))
                    .execute(&mut *tx)
                    .await?;
            }
            for (id, k) in &neu {
                sqlx::query("update bankumsatz set kennung = $2 where id = $1")
                    .bind(id)
                    .bind(k)
                    .execute(&mut *tx)
                    .await?;
            }
            sqlx::query("alter table bankumsatz enable trigger insert_only")
                .execute(&mut *tx)
                .await?;
        }
        for (a, b) in doppelt {
            let (a, b) = (&zeilen[a], &zeilen[b]);
            let gefragt: bool = sqlx::query_scalar(
                // Asked once; never for a line the person kept as a payment of its own (decide_held_back).
                "select exists(select 1 from rueckfrage where art = 'bankumsatz_doppelt' and bezug->>'umsatz_id' = $1)
                     or exists(select 1 from bankumsatz u join rueckfrage r on r.art = 'bankumsaetze_vorgelegt'
                                 and r.bezug->>'einlieferung_id' = u.einlieferung_id::text
                               cross join jsonb_array_elements(r.bezug->'zeilen') z
                               where u.id::text = $1 and (z->>'position')::int = u.position
                                 and (z->>'uebernommen')::boolean)",
            )
            .bind(b.0.to_string())
            .fetch_one(&mut *tx)
            .await?;
            if gefragt {
                continue;
            }
            let v = Uuid::new_v4();
            sqlx::query(
                "insert into vorgang (mandant_id, id, betrieb_id, zustand, erstellt_am, erstellt_von, geaendert_am)
                 values ($1, $2, $3, 'rueckfrage', now(), '{\"kind\": \"system\", \"name\": \"migration\"}', now())",
            )
            .bind(m)
            .bind(v)
            .bind(b.8)
            .execute(&mut *tx)
            .await?;
            let wer = b.7.clone().unwrap_or_else(|| b.4.clone());
            let (betrag, tag) = (DE.eur(zwei(b.3)), DE.tag(b.2));
            sqlx::query(
                "insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
                 values ($1, $2, $3, 'bankumsatz_doppelt', '[\"dieselbe_zahlung\", \"zwei_zahlungen\"]', 'offen', now(), $4)",
            )
            .bind(m)
            .bind(Uuid::new_v4())
            .bind(v)
            .bind(serde_json::json!({
                "umsatz_id": b.0.to_string(),
                "erster_umsatz_id": a.0.to_string(),
                "zeile": format!("{wer}, {betrag} vom {tag}, zweimal eingelesen?"),
                "frage_de": format!("Zwei Bankumsätze vom {tag} über {betrag} unterscheiden sich nur in Schreibweise oder Umbruch des Verwendungszwecks und kamen aus verschiedenen Einlieferungen: „{}“ und „{}“. Wurde dieselbe Zahlung zweimal eingelesen? Dann storniere die Buchung des zweiten Umsatzes und gleiche den Kontostand mit dem Kontoauszug ab; beantworte danach diese Rückfrage.", a.4, b.4),
                "frage_en": format!("Two Bankumsätze of {} for {} differ only in the case, spacing or wrapping of their reference text and came by different deliveries: \"{}\" and \"{}\". Was the same payment read twice? Then reverse the Buchung of the second line and check the balance against the bank statement; then answer this question.", b.2, zwei(b.3), a.4, b.4),
            }))
            .execute(&mut *tx)
            .await?;
            sqlx::query("insert into bankumsatz_vorgang (mandant_id, umsatz_id, vorgang_id) values ($1, $2, $3)")
                .bind(m)
                .bind(b.0)
                .bind(v)
                .execute(&mut *tx)
                .await?;
            geoeffnet += 1;
        }
        tx.commit().await?;
    }
    Ok(geoeffnet)
}

/// Every line held for a Bankkonto in the order its deliveries came, then the lines waiting in a
/// Rückfrage.
pub(crate) async fn gehalten_laden(ctx: &mut Ctx, bankkonto: Uuid) -> Result<Vec<Gehalten>, Error> {
    type Row = (
        Uuid,
        Uuid,
        NaiveDate,
        Betrag,
        Vec<u8>,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
        bool,
        chrono::DateTime<chrono::Utc>,
        bool,
    );
    // A line marked as read twice is held too: read again, it is that line (it is no new payment
    // and its row would collide); it is neither counted nor paired.
    mit_markierten(ctx, true).await?;
    let rows = sqlx::query_as::<_, Row>(
        "select u.id, u.einlieferung_id, u.buchungstag, coalesce(u.betrag_waehrung, u.betrag), u.kennung, u.bankreferenz,
                u.name, u.iban, u.verwendungszweck, e.kanal = 'datei_import', e.eingegangen_am, exists (
                  select 1 from bankumsatz_duplicate d where d.umsatz_id = u.id
                     and not exists (select 1 from bankumsatz_duplicate_revoked r where r.duplicate_id = d.id))
           from bankumsatz u join einlieferung e on e.id = u.einlieferung_id
          where u.bankkonto_id = $1 order by e.eingegangen_am, u.einlieferung_id, u.position",
    )
    .bind(bankkonto)
    .fetch_all(ctx.db())
    .await?;
    mit_markierten(ctx, false).await?;
    let mut out: Vec<Gehalten> = rows
        .into_iter()
        .map(|r| Gehalten {
            id: Some(r.0),
            einlieferung: Some(r.1),
            buchungstag: r.2,
            betrag: r.3,
            line_id: r.4,
            bankreferenz: r.5,
            name: r.6,
            iban: r.7,
            text: r.8,
            aus_datei: r.9,
            eingegangen: Some(r.10.date_naive()),
            offen: r.11,
        })
        .collect();
    out.extend(wartend(ctx, bankkonto).await?);
    Ok(out)
}

/// Whether the reads of this transaction see Bankumsätze marked as read twice (migration `bankumsatz_duplicate`).
pub(crate) async fn mit_markierten(ctx: &mut Ctx, an: bool) -> Result<(), Error> {
    sqlx::query("select set_config('decuma.with_marked', $1, true)")
        .bind(if an { "on" } else { "off" })
        .execute(ctx.db())
        .await?;
    Ok(())
}

/// A line held for a Bankkonto.
#[derive(Clone, Default)]
pub struct Gehalten {
    pub buchungstag: NaiveDate,
    pub betrag: Betrag,
    pub line_id: Vec<u8>,
    pub bankreferenz: Option<String>,
    /// The counterparty and the reference text, for pairing a line of another source (ADR 0060).
    pub name: Option<String>,
    pub iban: Option<String>,
    pub text: String,
    /// The Bankumsatz and its delivery; none for a line still waiting in a Rückfrage.
    pub id: Option<Uuid>,
    pub einlieferung: Option<Uuid>,
    /// Came by a file (Kanal `datei_import`), and the day its delivery arrived.
    pub aus_datei: bool,
    pub eingegangen: Option<NaiveDate>,
    /// Held back for the person (an open `bankumsaetze_vorgelegt`), answered as the same line, or a
    /// Bankumsatz marked as read twice: known again by bank reference or identity, never counted in
    /// a balance, never paired.
    pub offen: bool,
}

/// What an import adds: the places of the new lines, and of the lines held back for the person
/// (a file without balances repeating lines held already).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Einordnung {
    pub neu: Vec<usize>,
    pub vorgelegt: Vec<usize>,
    /// Lines without a booking date (MT940 over several days): held for a Rückfrage; the balance
    /// check of the file counts them, the Bankkonto does not until they are dated.
    pub datum_offen: Vec<usize>,
    /// Lines known by pairing (ADR 0060), counted among the known ones.
    pub gepaart: usize,
    /// Of the held-back lines, the held line each may be (place in the statement, index into the
    /// held lines): the hint of the Rückfrage.
    pub hinweise: Vec<(usize, usize)>,
}

/// Days a fetched line may lie off the file's booking day of the same payment: the provider dates
/// a line by its value date when the bank names no booking date (ADR 0060, amended 2026-12-04).
const VERSATZ_TAGE: i64 = 2;

/// Letters and digits in lower case: what two sources of one payment share of a text or a name.
fn kompakt(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The shortest text (letters and digits) that counts when found inside another: "1" is in
/// "Rechnung 17", but no source cuts a text down to so little.
const KURZ: usize = 4;

/// The same text read by two sources: equal letters and digits, or one inside the other (a source
/// adds a prefix such as `SVWZ+` or a reference number, or cuts a name short), the shorter one of
/// at least KURZ letters and digits.
fn gleich_gelesen(a: &str, b: &str) -> bool {
    let (a, b) = (kompakt(a), kompakt(b));
    let (k, l) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    k == l || k.chars().count() >= KURZ && l.contains(k.as_str())
}

/// The text a source gives a line; where it gives none (a provider fetching a card payment names
/// only the merchant), the counterparty's name, which the other source's text then has to carry.
fn gelesen<'a>(text: &'a str, name: &'a Option<String>) -> &'a str {
    match name {
        Some(n) if kompakt(text).is_empty() => n,
        _ => text,
    }
}

/// Whether nothing tells two counterparties apart: the IBAN where both carry one, else the name
/// where both carry one; a side naming neither decides nothing (ADR 0060).
fn gegenseite_vereinbar(a: (&Option<String>, &Option<String>), b: (&Option<String>, &Option<String>)) -> bool {
    let iban = |i: &Option<String>| i.as_deref().map(|i| i.replace(' ', "").to_uppercase());
    match (iban(a.0), iban(b.0)) {
        (Some(x), Some(y)) => x == y,
        _ => match (a.1, b.1) {
            (Some(x), Some(y)) => gleich_gelesen(x, y),
            _ => true,
        },
    }
}

/// What the lines of a statement that neither bank reference nor identity knows are among the held
/// lines of another source (ADR 0060, amended 2026-12-04).
#[derive(Debug, Default)]
pub(crate) struct Paarung {
    /// The held line a line is (index into the held lines).
    pub paar: Vec<Option<usize>>,
    /// A held line a line may be that no rule decides: the hint of the Rückfrage.
    pub hinweis: Vec<Option<usize>>,
}

/// Pairs the lines of a statement with held lines of another source: a fetched statement with any
/// held line, any other with the held lines that did not come the same way (file or not), never
/// two lines that both carry a bank reference. A pair has the same amount, counterparties that do
/// not differ and the same text (`gleich_gelesen`; a line without text by its name, `gelesen`); day
/// and amount alone never pair. On its day, a
/// group of lines that all fit each other pairs by rank (first with first: two equal payments stay
/// two, a third is new); a group where they do not decides nothing. A line without candidate on
/// its day pairs with a held line up to VERSATZ_TAGE off only when each is the other's only
/// candidate, and only with `fenster` and inside the overlap of both sources: the held line's day
/// within the days of this statement, and this line's day within the days of the held line's
/// delivery. Where the periods only touch (a file to the 10th, a fetch from the 11th) a recurring
/// payment of the next day is another payment, so no day is crossed there. Within a group, lines
/// with equal letters and digits pair first, the rest by rank. A line left without pair gets as
/// hint a held line of its amount on its day, or a fitting one within the days. Lines known
/// otherwise (`bekannt`) and the held lines they are take no part; nor does a line held back for
/// the person or marked as read twice (`offen`).
// ponytail: quadratic in the lines of a statement and the held lines; an index by amount once statements hold thousands.
pub(crate) fn per_gegenueber(
    gehalten: &[Gehalten],
    a: &Auszug,
    ids: &[Vec<u8>],
    bekannt: &[bool],
    fenster: bool,
) -> Paarung {
    use std::collections::{HashMap, HashSet};
    let n = a.zeilen.len();
    let mut p = Paarung {
        paar: vec![None; n],
        hinweis: vec![None; n],
    };
    let datei = a.format != "api";
    let verbraucht: HashSet<&[u8]> = (0..n).filter(|&i| bekannt[i]).map(|i| ids[i].as_slice()).collect();
    let referenzen: HashSet<&str> = a.zeilen.iter().filter_map(|z| z.bankreferenz.as_deref()).collect();
    let frei: Vec<usize> = (0..gehalten.len())
        .filter(|&j| {
            let g = &gehalten[j];
            !g.offen
                && (a.abgerufen || g.aus_datei != datei)
                && !verbraucht.contains(g.line_id.as_slice())
                && !g.bankreferenz.as_deref().is_some_and(|r| referenzen.contains(r))
        })
        .collect();
    let offen: Vec<usize> = (0..n)
        .filter(|&i| !bekannt[i] && !a.zeilen[i].buchungstag_offen)
        .collect();
    let abstand = |i: usize, j: usize| (a.zeilen[i].buchungstag - gehalten[j].buchungstag).num_days().abs();
    let nah = |i: usize, j: usize| {
        let (z, g) = (&a.zeilen[i], &gehalten[j]);
        zwei(z.betrag) == zwei(g.betrag)
            && abstand(i, j) <= VERSATZ_TAGE
            && (z.bankreferenz.is_none() || g.bankreferenz.is_none())
    };
    let passt = |i: usize, j: usize| {
        let (z, g) = (&a.zeilen[i], &gehalten[j]);
        nah(i, j)
            && gegenseite_vereinbar((&z.iban, &z.name), (&g.iban, &g.name))
            && gleich_gelesen(gelesen(&z.verwendungszweck, &z.name), gelesen(&g.text, &g.name))
    };
    let am_tag = |i: usize, j: usize| abstand(i, j) == 0 && passt(i, j);
    let exakt = |i: usize, j: usize| {
        let (z, g) = (&a.zeilen[i], &gehalten[j]);
        kompakt(gelesen(&z.verwendungszweck, &z.name)) == kompakt(gelesen(&g.text, &g.name))
    };
    // The days each source covers: this statement's dated lines, a held delivery's lines.
    let tage = a.zeilen.iter().filter(|z| !z.buchungstag_offen).map(|z| z.buchungstag);
    let diese = tage.clone().min().zip(tage.max());
    let mut lieferungen: HashMap<Uuid, (NaiveDate, NaiveDate)> = HashMap::new();
    for g in gehalten.iter().filter(|g| !g.offen) {
        if let Some(e) = g.einlieferung {
            let t = lieferungen.entry(e).or_insert((g.buchungstag, g.buchungstag));
            *t = (t.0.min(g.buchungstag), t.1.max(g.buchungstag));
        }
    }
    let im_ueberlapp = |i: usize, j: usize| {
        let (z, g) = (&a.zeilen[i], &gehalten[j]);
        let drin = |t: NaiveDate, (von, bis): (NaiveDate, NaiveDate)| von <= t && t <= bis;
        fenster
            && diese.is_some_and(|p| drin(g.buchungstag, p))
            && g.einlieferung
                .and_then(|e| lieferungen.get(&e))
                .is_some_and(|&p| drin(z.buchungstag, p))
    };
    let mut benutzt = vec![false; gehalten.len()];
    let (mut z_tag, mut g_tag) = (vec![false; n], vec![false; gehalten.len()]);
    for &start in &offen {
        if z_tag[start] || !frei.iter().any(|&j| am_tag(start, j)) {
            continue;
        }
        // The lines of this day joined by fitting each other, on both sides.
        let (mut zs, mut gs) = (vec![start], vec![]);
        z_tag[start] = true;
        loop {
            let vorher = zs.len() + gs.len();
            for &j in &frei {
                if !g_tag[j] && zs.iter().any(|&i| am_tag(i, j)) {
                    g_tag[j] = true;
                    gs.push(j);
                }
            }
            for &i in &offen {
                if !z_tag[i] && gs.iter().any(|&j| am_tag(i, j)) {
                    z_tag[i] = true;
                    zs.push(i);
                }
            }
            if zs.len() + gs.len() == vorher {
                break;
            }
        }
        if zs.iter().all(|&i| gs.iter().all(|&j| am_tag(i, j))) {
            zs.sort_unstable();
            gs.sort_unstable();
            let mut rest = vec![];
            for &i in &zs {
                match gs.iter().position(|&j| exakt(i, j)) {
                    Some(x) => {
                        let j = gs.remove(x);
                        p.paar[i] = Some(j);
                        benutzt[j] = true;
                    }
                    None => rest.push(i),
                }
            }
            for (&i, &j) in rest.iter().zip(&gs) {
                p.paar[i] = Some(j);
                benutzt[j] = true;
            }
        }
    }
    for &i in offen.iter().filter(|&&i| !z_tag[i]) {
        let kandidaten: Vec<usize> = frei
            .iter()
            .copied()
            .filter(|&j| !g_tag[j] && !benutzt[j] && passt(i, j))
            .collect();
        if let [j] = kandidaten[..]
            && offen.iter().filter(|&&x| passt(x, j)).count() == 1
            && im_ueberlapp(i, j)
        {
            p.paar[i] = Some(j);
            benutzt[j] = true;
        }
    }
    for &i in &offen {
        if p.paar[i].is_none() {
            p.hinweis[i] = frei
                .iter()
                .copied()
                .find(|&j| !benutzt[j] && (nah(i, j) && abstand(i, j) == 0 || passt(i, j)));
        }
    }
    p
}

/// Which lines of the file the held lines contain by the bank's reference: a line counts as held
/// when as many held lines carry its reference, booking day and amount as its rank among such lines
/// of the file (the items of one batch entry share the reference of the entry).
fn per_referenz(gehalten: &[Gehalten], a: &Auszug) -> Vec<bool> {
    use std::collections::HashMap;
    let mut zahl: HashMap<(&str, NaiveDate, Betrag), usize> = HashMap::new();
    for g in gehalten {
        if let Some(r) = g.bankreferenz.as_deref() {
            *zahl.entry((r, g.buchungstag, zwei(g.betrag))).or_default() += 1;
        }
    }
    let mut rang: HashMap<(&str, NaiveDate, Betrag), usize> = HashMap::new();
    a.zeilen
        .iter()
        .map(|z| match z.bankreferenz.as_deref() {
            Some(r) => {
                let k = (r, z.buchungstag, zwei(z.betrag));
                let n = rang.entry(k).or_default();
                *n += 1;
                *n <= zahl.get(&k).copied().unwrap_or(0)
            }
            None => false,
        })
        .collect()
}

/// Which lines of a statement are new (their places in it), after the continuity checks; pure, so
/// that a refusal leaves nothing. `gehalten`: every line held for the Bankkonto. A line is held
/// already by its line id or by the bank's reference.
// ponytail: every line of the Bankkonto is read per import; a range query once accounts hold years.
pub fn einordnen(
    anfangssaldo: Betrag,
    eroeffnet_am: NaiveDate,
    gehalten: &[Gehalten],
    a: &Auszug,
) -> Result<Einordnung, Error> {
    let ids = line_ids(&a.zeilen);
    let referenz = per_referenz(gehalten, a);
    let held_by_id = |i: usize| gehalten.iter().any(|g| g.line_id == ids[i]);
    let bekannt: Vec<bool> = (0..ids.len()).map(|i| referenz[i] || held_by_id(i)).collect();
    let p = per_gegenueber(gehalten, a, &ids, &bekannt, true);
    let hinweise = |stellen: &[usize]| -> Vec<(usize, usize)> {
        stellen.iter().filter_map(|&i| p.hinweis[i].map(|j| (i, j))).collect()
    };
    let gepaart = p.paar.iter().filter(|x| x.is_some()).count();
    let Some(s) = a.salden else {
        // Without balances nothing tells a repeated line from a second equal payment: a line equal
        // to a held one that the bank's reference does not identify is held back for the person,
        // and so is one with a hint (ADR 0060). A fetched line is the bank's own: one equal to a
        // held line (same identity and rank) is that line, re-read in the overlap (ADR 0058, 0060).
        // A line held back already is not asked again.
        let wartet = |i: usize| gehalten.iter().any(|g| g.offen && g.line_id == ids[i]);
        let mut e = Einordnung {
            gepaart,
            ..Default::default()
        };
        for (i, &per_ref) in referenz.iter().enumerate() {
            if per_ref || wartet(i) || (a.abgerufen && held_by_id(i)) || p.paar[i].is_some() {
            } else if held_by_id(i) || p.hinweis[i].is_some() {
                e.vorgelegt.push(i);
            } else {
                e.neu.push(i);
            }
        }
        e.hinweise = hinweise(&e.vorgelegt);
        return Ok(e);
    };
    // A line held back for the person counts in no balance.
    let gezaehlt = || gehalten.iter().filter(|g| !g.offen);
    let datiert = || a.zeilen.iter().filter(|z| !z.buchungstag_offen).map(|z| z.buchungstag);
    let erster = datiert().min().unwrap_or(s.ende.datum);
    // With an undated line, the lines held up to the closing balance's day (it may have been dated
    // on any day of the statement).
    let letzter = match a.zeilen.iter().any(|z| z.buchungstag_offen) {
        true => s.ende.datum,
        false => datiert().max().unwrap_or(s.ende.datum),
    };
    // A line without booking date is known by its bank reference and amount alone (it was dated
    // when answered); else it waits, counted for this file only.
    let mut datum_offen = vec![];
    for (i, z) in a.zeilen.iter().enumerate().filter(|(_, z)| z.buchungstag_offen) {
        let gleich =
            |g: &&Gehalten| g.bankreferenz.is_some() && g.bankreferenz == z.bankreferenz && g.betrag == z.betrag;
        if !gehalten.iter().any(|g| gleich(&g)) {
            datum_offen.push(i);
        }
    }
    // Balance continuity: a rule of the product, not of the law. The kb derives "CLBD of one
    // statement = OPBD of the next" from the meaning of the codes and marks it unverified as a
    // rule of the DK; the product requires it so that a gap in the bank data fails loudly.
    let davor: Vec<_> = gezaehlt().filter(|g| g.buchungstag < erster).collect();
    let vorher_am = davor.iter().map(|g| g.buchungstag).max();
    let gehalten_saldo = Saldo {
        betrag: anfangssaldo + davor.iter().map(|g| g.betrag).sum::<Betrag>(),
        datum: vorher_am.unwrap_or(eroeffnet_am),
    };
    if gehalten_saldo.betrag != s.anfang.betrag {
        let (gb, gd, fb, fd) = (
            gehalten_saldo.betrag,
            gehalten_saldo.datum,
            s.anfang.betrag,
            s.anfang.datum,
        );
        let d = fb - gb;
        let summe: Betrag = a.zeilen.iter().map(|z| z.betrag).sum();
        let (berechnet, schluss) = (gb + summe, s.ende.betrag);
        let erst = if vorher_am.is_some() {
            ""
        } else {
            " (the opening balance of the Bankkonto)"
        };
        let (fb_de, fd_de, gb_de, gd_de, summe_de, berechnet_de, schluss_de, d_de, erster_de) = (
            DE.eur(fb),
            DE.tag(fd),
            DE.eur(gb),
            DE.tag(gd),
            DE.eur(summe),
            DE.eur(berechnet),
            DE.eur(schluss),
            DE.eur(d),
            DE.tag(erster),
        );
        let erst_de = if vorher_am.is_some() {
            ""
        } else {
            " (der Anfangssaldo des Bankkontos)"
        };
        return Err(konflikt(
            format!(
                "the opening balance of the file, {fb} on {fd}, does not continue the balance of the lines held, {gb} on {gd}{erst}, {d} apart: the balance held plus the lines of the file ({summe}) gives {berechnet}, the file closes with {schluss}; nothing of the file is imported. Statements must follow without a gap: a rule of this product, so that a missing statement is noticed"
            ),
            format!(
                "Der Anfangssaldo der Datei, {fb_de} zum {fd_de}, schließt nicht an den Saldo der vorhandenen Umsätze an, {gb_de} zum {gd_de}{erst_de}: Bestand vor der Datei {gb_de} zuzüglich der Umsätze der Datei {summe_de} ergibt {berechnet_de}, die Datei schließt mit {schluss_de}, Differenz {d_de}; nichts aus der Datei wird importiert. Kontoauszüge müssen lückenlos aufeinander folgen: eine Regel dieses Produkts, damit ein fehlender Auszug auffällt."
            ),
        )
        .next(format!("Import the missing statement first (the lines after {gd} and before {erster}), then this file again."))
        .next_de(format!("Fehlenden Kontoauszug zuerst importieren (die Umsätze nach dem {gd_de} und vor dem {erster_de}), dann diese Datei erneut.")));
    }
    let neu: Vec<usize> = (0..ids.len())
        .filter(|&i| !a.zeilen[i].buchungstag_offen && !bekannt[i] && p.paar[i].is_none())
        .collect();
    // The lines held for the days of the file plus the new ones must lead to its closing balance: a
    // line held for these days that the file does not have (or the reverse) is a conflict, never merged.
    let fest = anfangssaldo
        + gezaehlt()
            .filter(|g| g.buchungstag <= letzter)
            .map(|g| g.betrag)
            .sum::<Betrag>()
        + datum_offen.iter().map(|&i| a.zeilen[i].betrag).sum::<Betrag>();
    let mit = |stellen: &[usize]| fest + stellen.iter().map(|&i| a.zeilen[i].betrag).sum::<Betrag>();
    // A line with a hint that the closing balance shows to be held already waits for the person;
    // one it shows to be new is new (ADR 0060).
    let ohne: Vec<usize> = neu.iter().copied().filter(|&i| p.hinweis[i].is_none()).collect();
    let (neu, vorgelegt): (Vec<usize>, Vec<usize>) = if ohne.len() < neu.len() && mit(&ohne) == s.ende.betrag {
        let v = neu.iter().copied().filter(|&i| p.hinweis[i].is_some()).collect();
        (ohne, v)
    } else {
        (neu, vec![])
    };
    let danach = mit(&neu);
    if danach != s.ende.betrag {
        let refs = |neu_: bool| {
            let r: Vec<&str> = (0..ids.len())
                .filter(|i| neu.contains(i) == neu_)
                .filter_map(|i| a.zeilen[i].bankreferenz.as_deref())
                .collect();
            if r.is_empty() { "-".to_string() } else { r.join(", ") }
        };
        let (alt, frisch) = (refs(false), refs(true));
        let (erster_de, letzter_de) = (DE.tag(erster), DE.tag(letzter));
        return Err(konflikt(
            format!(
                "the lines held from {erster} to {letzter} lead to {danach}, the file closes with {} on {}; nothing of the file is imported. Lines held already: {alt}; new: {frisch}",
                s.ende.betrag, s.ende.datum
            ),
            format!(
                "Die vorhandenen Umsätze vom {erster_de} bis {letzter_de} führen zu {}, die Datei schließt mit {} zum {}; nichts aus der Datei wird importiert. Schon eingelesen: {alt}; neu: {frisch}.",
                DE.eur(danach),
                DE.eur(s.ende.betrag),
                DE.tag(s.ende.datum)
            ),
        )
        .next(format!("Compare the Bankumsätze from {erster} to {letzter} with the statement (bank_transaction.list)."))
        .next_de(format!("Vergleiche die Bankumsätze vom {erster_de} bis {letzter_de} mit dem Kontoauszug unter Bank.")));
    }
    Ok(Einordnung {
        neu,
        hinweise: hinweise(&vorgelegt),
        vorgelegt,
        datum_offen,
        gepaart,
    })
}

/// What a held-back line may be, in the words of its Rückfrage.
pub(crate) fn hinweis(g: &Gehalten) -> String {
    let quelle = if g.aus_datei {
        "aus der Datei"
    } else {
        "aus einer früheren Lieferung"
    };
    let vom = g.eingegangen.map(|t| format!(" vom {}", DE.tag(t))).unwrap_or_default();
    let wer = g.name.as_deref().map(|n| format!(", {n}")).unwrap_or_default();
    format!(
        "Möglicherweise schon {quelle}{vom} eingelesen: Umsatz vom {}{wer}, {}, „{}“.",
        DE.tag(g.buchungstag),
        DE.eur(zwei(g.betrag)),
        g.text
    )
}

/// The lines at `stellen` as a Rückfrage lists them; an undated one without booking day.
pub(crate) fn vorlegen(a: &Auszug, stellen: &[usize]) -> Vec<VorgelegteZeile> {
    stellen
        .iter()
        .enumerate()
        .map(|(n, &i)| {
            let z = &a.zeilen[i];
            VorgelegteZeile {
                nr: n as u32 + 1,
                position: i as i32 + 1,
                buchungstag: (!z.buchungstag_offen).then_some(z.buchungstag),
                valuta: z.valuta,
                betrag: zwei(z.betrag),
                name: z.name.clone(),
                iban: z.iban.clone(),
                verwendungszweck: z.verwendungszweck.clone(),
                bankreferenz: z.bankreferenz.clone(),
                ende_zu_ende_referenz: z.ende_zu_ende_referenz.clone(),
                original: z.original.clone(),
                return_reason: z.return_reason.clone(),
                buchungstag_ohne_jahr: z.buchungstag_ohne_jahr.map(|(m, d)| format!("{m:02}-{d:02}")),
                uebernommen: None,
                possible_duplicate_of: None,
                bank_transaction_id: None,
                hint: None,
            }
        })
        .collect()
}

/// A line held back by an import: equal to a line held already (a file without balances), or
/// without booking day (MT940 over several days).
#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VorgelegteZeile {
    pub nr: u32,
    /// Its place in the file.
    pub position: i32,
    /// None: the file names none (the value date is a hint only).
    #[serde(rename = "posting_date", alias = "buchungstag")]
    pub buchungstag: Option<NaiveDate>,
    #[serde(rename = "value_date", alias = "valuta")]
    pub valuta: Option<NaiveDate>,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub name: Option<String>,
    pub iban: Option<String>,
    #[serde(rename = "remittance_info", alias = "verwendungszweck")]
    pub verwendungszweck: String,
    #[serde(rename = "bank_reference", alias = "bankreferenz")]
    pub bankreferenz: Option<String>,
    #[serde(default)]
    pub ende_zu_ende_referenz: Option<String>,
    #[serde(default)]
    pub return_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<bankformat::Original>,
    /// MT940: the booking date as month and day ("MM-TT"), its year not yet known.
    #[serde(default)]
    pub buchungstag_ohne_jahr: Option<String>,
    /// After the answer of bankumsaetze_vorgelegt: true taken as a new payment, false dropped as
    /// read already; None while open.
    #[serde(default)]
    pub uebernommen: Option<bool>,
    /// A held Bankumsatz this line may be, which no rule decides, and the hint naming it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub possible_duplicate_of: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// A stored Bankumsatz the repair held back (`bank_transaction.mark_duplicates`): taken over, its
    /// mark is revoked; otherwise it stays marked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bank_transaction_id: Option<Uuid>,
}

impl VorgelegteZeile {
    /// A movement with one of these accounts (of employees) as bank_transaction.list shows it to a
    /// member without "Sieht Lohn": amount, days and bank reference stay.
    pub(crate) fn ohne_lohn(mut self, ibans: &std::collections::BTreeSet<String>) -> Self {
        let iban = self.iban.as_deref().map(|i| i.replace(' ', "").to_uppercase());
        if iban.is_some_and(|i| ibans.contains(&i)) {
            self.name = Some("Lohnzahlung".into());
            self.iban = None;
            self.verwendungszweck = "Lohnzahlung".into();
            self.ende_zu_ende_referenz = None;
            self.original = None;
            self.hint = None;
        }
        self
    }
    fn zeile(&self) -> Line {
        Line {
            buchungstag: self.buchungstag.unwrap_or_default(),
            valuta: self.valuta,
            betrag: self.betrag,
            name: self.name.clone(),
            iban: self.iban.clone(),
            verwendungszweck: self.verwendungszweck.clone(),
            bankreferenz: self.bankreferenz.clone(),
            ende_zu_ende_referenz: self.ende_zu_ende_referenz.clone(),
            return_reason: self.return_reason.clone(),
            original: self.original.clone(),
            buchungstag_ohne_jahr: self.buchungstag_ohne_jahr.as_deref().and_then(|x| {
                let (m, d) = x.split_once('-')?;
                Some((m.parse().ok()?, d.parse().ok()?))
            }),
            ..Default::default()
        }
    }
}

/// The euro amount of a line of an account in another currency, a documented rate or amount the
/// person gave for the line (an exchange from the euro account: the euro amount actually charged),
/// else the reference rate of the booking day or the last one before it (`waehrung::referenzkurs`;
/// kb waehrungsumrechnung.md, "Bankkonto in fremder Währung", Regel Nr. 1 to 3). Returns (euro,
/// rate, source, day of the rate).
pub fn euro_betrag(
    betrag: Betrag,
    tag: NaiveDate,
    angabe: Option<&KursAngabe>,
    referenz: Option<(NaiveDate, Betrag, &'static str)>,
) -> Option<(Betrag, Betrag, &'static str, NaiveDate)> {
    let vorzeichen = |x: Betrag| if betrag < Betrag::ZERO { -x.abs() } else { x.abs() };
    match angabe {
        Some(KursAngabe {
            betrag_eur: Some(e), ..
        }) if !e.is_zero() => {
            let e = vorzeichen(zwei(*e));
            Some((e, (betrag / e).round_dp(6), "umtausch", tag))
        }
        Some(KursAngabe { kurs: Some(k), .. }) if *k > Betrag::ZERO => Some((
            vorzeichen(crate::ausgaben::umrechnen(betrag.abs(), *k)),
            *k,
            "angabe",
            tag,
        )),
        _ => {
            let (t, k, quelle) = referenz?;
            Some((vorzeichen(crate::ausgaben::umrechnen(betrag.abs(), k)), k, quelle, t))
        }
    }
}

/// A documented rate or euro amount of one line of a statement in another currency.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KursAngabe {
    /// The line of the file, counted from 1.
    pub position: u32,
    /// The euro amount actually charged or credited (an exchange from the euro account).
    #[serde(default)]
    pub betrag_eur: Option<Betrag>,
    /// The rate the bank states for the line (units of the currency per euro).
    #[serde(default)]
    #[serde(rename = "exchange_rate")]
    pub kurs: Option<Betrag>,
    /// What documents it (the euro account's statement, the bank's notice).
    pub nachweis: String,
}

#[allow(clippy::too_many_arguments)]
async fn umsatz_einfuegen(
    ctx: &mut Ctx,
    bankkonto: Uuid,
    einlieferung: Uuid,
    beleg: Uuid,
    position: i32,
    z: &Line,
    line_id: &[u8],
    angabe: Option<&KursAngabe>,
) -> Result<Uuid, Error> {
    let id = Uuid::new_v4();
    let waehrung: String = sqlx::query_scalar("select waehrung from bankkonto where id = $1")
        .bind(bankkonto)
        .fetch_one(ctx.db())
        .await?;
    // ponytail: the rate table is read per line; a cache per import when files grow large.
    let fremd = if waehrung == "EUR" {
        None
    } else {
        let referenz = crate::waehrung::referenzkurs(ctx, &waehrung, z.buchungstag).await?;
        let x = euro_betrag(z.betrag, z.buchungstag, angabe, referenz).ok_or_else(|| {
            validation(
                format!("no reference rate for {waehrung} on {} is known yet (line {position})", z.buchungstag),
                format!("Für {waehrung} liegt zum {} noch kein Tageskurs vor (Umsatz {position}).", DE.tag(z.buchungstag)),
            )
            .next(format!("Record the rate of the day from the ECB's publication or the bank's notice (reference_rate.record), or give the rate the bank states for line {position} (kurse: position, kurs, nachweis), or the euro amount of an exchange."))
            .next_de(format!("Erfasse den Tageskurs aus der Veröffentlichung der EZB oder der Mitteilung der Bank, oder gib für Umsatz {position} den Kurs laut Bank mit Nachweis an, oder den Euro-Betrag eines Umtauschs."))
        })?;
        Some(x)
    };
    sqlx::query(
        "insert into bankumsatz (mandant_id, id, bankkonto_id, einlieferung_id, beleg_id, position, buchungstag, valuta,
           betrag, name, iban, verwendungszweck, bankreferenz, kennung, ende_zu_ende_referenz, eintrag_betrag,
           waehrung, betrag_waehrung, kurs, kursquelle, kurstag, return_reason, original)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(bankkonto)
    .bind(einlieferung)
    .bind(beleg)
    .bind(position)
    .bind(z.buchungstag)
    .bind(z.valuta)
    .bind(fremd.map_or(zwei(z.betrag), |f| f.0))
    .bind(&z.name)
    .bind(&z.iban)
    .bind(&z.verwendungszweck)
    .bind(&z.bankreferenz)
    .bind(line_id)
    .bind(&z.ende_zu_ende_referenz)
    .bind(z.eintrag_betrag.map(zwei))
    .bind(fremd.map(|_| waehrung.clone()))
    .bind(fremd.map(|_| zwei(z.betrag)))
    .bind(fremd.map(|f| f.1))
    .bind(fremd.map(|f| f.2))
    .bind(fremd.map(|f| f.3))
    .bind(&z.return_reason)
    .bind(z.original.as_ref().map(json).transpose()?)
    .execute(ctx.db())
    .await?;
    Ok(id)
}

/// One Rückfrage `buchungstag_fehlt` for the undated lines of a statement from `von` to `bis`;
/// they count in the balance at once (`wartend`).
async fn buchungstag_rueckfrage(
    ctx: &mut Ctx,
    k: &Bankkonto,
    mut bezug: serde_json::Value,
    zeilen: Vec<VorgelegteZeile>,
    von: NaiveDate,
    bis: NaiveDate,
) -> Result<Uuid, Error> {
    let n = zeilen.len();
    bezug["zeilen"] = serde_json::json!(zeilen);
    bezug["von"] = serde_json::json!(von);
    bezug["bis"] = serde_json::json!(bis);
    bezug["zeile"] = serde_json::json!(format!("{n} Umsätze ohne Buchungstag, {}", k.name));
    bezug["frage_de"] = serde_json::json!(format!(
        "{n} Umsätze dieser Datei nennen keinen Buchungstag; der Auszug umfasst den {} bis {}. An welchem Tag ist jeder gebucht? Die Valuta steht als Hinweis dabei; im Kontostand zählen sie schon, gebucht werden sie nach deiner Antwort.",
        DE.tag(von),
        DE.tag(bis)
    ));
    bezug["frage_en"] = serde_json::json!(format!(
        "{n} lines of this file name no booking day; the statement covers {von} to {bis}. On which day is each booked? The value date is shown as a hint; they count in the balance already and are booked after your answer."
    ));
    let v = crate::eingang::vorgang_anlegen(ctx, k.betrieb_id).await?;
    let id = crate::eingang::rueckfrage_anlegen(ctx, v, "buchungstag_fehlt", &[], bezug).await?;
    ctx.warn(
        "buchungstag_fehlt",
        &format!("{n} lines name no booking day: they count in the balance, their booking day and Buchung wait for you (bank_transaction.set_posting_date)."),
        &format!("{n} Umsätze nennen keinen Buchungstag: Sie zählen im Kontostand, ihr Buchungstag und ihre Buchung warten auf dich, in der Rückfrage im Eingang."),
    );
    Ok(id)
}

/// One Rückfrage `anfangsdatum_fehlt` for an MT940 statement whose opening balance has no date:
/// every line waits for it and counts in the balance at once.
async fn anfangsdatum_rueckfrage(
    ctx: &mut Ctx,
    k: &Bankkonto,
    mut bezug: serde_json::Value,
    zeilen: Vec<VorgelegteZeile>,
    bis: NaiveDate,
) -> Result<Uuid, Error> {
    let n = zeilen.len();
    bezug["zeilen"] = serde_json::json!(zeilen);
    bezug["bis"] = serde_json::json!(bis);
    bezug["zeile"] = serde_json::json!(format!("Datum des Anfangssaldos fehlt, {}", k.name));
    bezug["frage_de"] = serde_json::json!(format!(
        "Das Datum des Anfangssaldos fehlt (000000). Ab welchem Tag läuft dieser Auszug? Der Schlusssaldo trägt den {}. Die {n} Umsätze zählen im Kontostand schon, gebucht werden sie nach deiner Antwort.",
        DE.tag(bis)
    ));
    bezug["frage_en"] = serde_json::json!(format!(
        "The date of the opening balance is missing (000000). From which day does this statement run? The closing balance is dated {bis}. The {n} lines count in the balance already and are booked after your answer."
    ));
    let v = crate::eingang::vorgang_anlegen(ctx, k.betrieb_id).await?;
    let id = crate::eingang::rueckfrage_anlegen(ctx, v, "anfangsdatum_fehlt", &[], bezug).await?;
    ctx.warn(
        "anfangsdatum_fehlt",
        "The opening balance names no date: the lines count in the balance, their booking days wait for the day the statement runs from (bank_import.set_start_date).",
        "Der Anfangssaldo nennt kein Datum: Die Umsätze zählen im Kontostand, ihre Buchungstage warten auf den Tag, ab dem der Auszug läuft; beantworte die Rückfrage im Eingang.",
    );
    Ok(id)
}

/// Checks and stores one Einlieferung of lines; refused as a whole, nothing of it is stored.
#[allow(clippy::too_many_arguments)]
async fn einspielen(
    ctx: &mut Ctx,
    k: &Bankkonto,
    a: Auszug,
    datei: Vec<u8>,
    medientyp: &str,
    kanal: &str,
    kurse: &[KursAngabe],
    beginn: Option<NaiveDate>,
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
    // The statement is read in the currency of its account (kb waehrungsumrechnung.md, "Folgen für die Software").
    // A file without its currency (a CSV profile without one, an API delivery) is in EUR.
    let w = a.waehrung.clone().unwrap_or_else(|| "EUR".into());
    if w != k.waehrung {
        return Err(validation(
            format!("the statement is in {w}, the Bankkonto in {}; a CSV file is read in the currency of its mapping profile (currency, EUR when none)", k.waehrung),
            format!("Der Auszug lautet auf {w}, das Bankkonto auf {}; eine CSV-Datei wird in der Währung ihres Zuordnungsprofils gelesen (ohne Angabe EUR).", k.waehrung),
        )
        .next("Add the Bankkonto in the currency of the file (bank_account.create with waehrung), or give a mapping profile with that currency (bank_profile.update, currency).")
        .next_de("Lege das Bankkonto in der Währung der Datei an, oder nimm ein Zuordnungsprofil mit dieser Währung."));
    }
    bankformat::saldenprobe(&a)?;
    if let Some(z) = a
        .zeilen
        .iter()
        .find(|z| !z.buchungstag_offen && z.buchungstag < k.eroeffnet_am)
    {
        return Err(validation(
            format!("a line is booked on {}, before the opening balance of the Bankkonto on {}", z.buchungstag, k.eroeffnet_am),
            format!(
                "Ein Umsatz ist am {} gebucht, vor dem Anfangssaldo des Bankkontos zum {}.",
                DE.tag(z.buchungstag),
                DE.tag(k.eroeffnet_am)
            ),
        )
        .next("Set the opening balance of the Bankkonto to an earlier day (bank_account.update, while it has no lines), or import from that day on.")
        .next_de("Setze den Anfangssaldo des Bankkontos auf einen früheren Tag (solange es keine Umsätze hat) oder importiere ab diesem Tag."));
    }
    if let (Some(zu), Some(z)) = (
        k.geschlossen_am,
        a.zeilen
            .iter()
            .find(|z| !z.buchungstag_offen && Some(z.buchungstag) > k.geschlossen_am),
    ) {
        return Err(konflikt(
            format!("the Bankkonto is closed on {zu}; a line is booked on {}", z.buchungstag),
            format!(
                "Das Bankkonto ist zum {} geschlossen; ein Umsatz ist am {} gebucht.",
                DE.tag(zu),
                DE.tag(z.buchungstag)
            ),
        ));
    }
    let gehalten = gehalten_laden(ctx, k.bankkonto_id).await?;
    let einordnung = einordnen(k.anfangssaldo, k.eroeffnet_am, &gehalten, &a)?;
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
                    wert: a.bis().unwrap_or(k.eroeffnet_am),
                    zustand: Zustand::Gelesen,
                }),
                ..Default::default()
            };
            belegdaten_schreiben(ctx, b, "struktur", &f, None).await?;
            b
        }
    };
    let ids = line_ids(&a.zeilen);
    let mut neu = vec![];
    for &pos in &einordnung.neu {
        let z = &a.zeilen[pos];
        let position = i32::try_from(pos + 1).map_err(internal)?;
        let angabe = kurse.iter().find(|x| x.position as usize == pos + 1);
        neu.push(umsatz_einfuegen(ctx, k.bankkonto_id, einlieferung, beleg, position, z, &ids[pos], angabe).await?);
    }
    // Lines before the bookkeeping start are stored and deduplicated, but open no Vorgang (ADR 0058, 0060).
    let im_zeitraum: Vec<Uuid> = einordnung
        .neu
        .iter()
        .zip(&neu)
        .filter(|&(&pos, _)| beginn.is_none_or(|b| a.zeilen[pos].buchungstag >= b))
        .map(|(_, &id)| id)
        .collect();
    crate::abgleich::nach_import(ctx, &im_zeitraum).await?;
    if !neu.is_empty() {
        ctx.emit(
            "bank_transaction.received",
            serde_json::json!({ "bankkonto_id": k.bankkonto_id, "anzahl": neu.len() }),
        );
    }
    let mut rueckfrage_ids = vec![];
    let vorgelegt = einordnung.vorgelegt.len();
    if vorgelegt > 0 {
        let mut zeilen = vorlegen(&a, &einordnung.vorgelegt);
        for (z, pos) in zeilen.iter_mut().zip(&einordnung.vorgelegt) {
            if let Some(&(_, j)) = einordnung.hinweise.iter().find(|(i, _)| i == pos) {
                z.possible_duplicate_of = gehalten[j].id;
                z.hint = Some(hinweis(&gehalten[j]));
            }
        }
        let hinweise: String = zeilen
            .iter()
            .filter_map(|z| z.hint.as_ref().map(|h| format!(" Nr. {}: {h}", z.nr)))
            .collect();
        let v = crate::eingang::vorgang_anlegen(ctx, k.betrieb_id).await?;
        rueckfrage_ids.push(
            crate::eingang::rueckfrage_anlegen(
                ctx,
                v,
                "bankumsaetze_vorgelegt",
                &[],
                serde_json::json!({
                    "bankkonto_id": k.bankkonto_id, "einlieferung_id": einlieferung, "beleg_id": beleg, "zeilen": zeilen,
                    "zeile": format!("{vorgelegt} {} zur Entscheidung, {}", if vorgelegt == 1 { "Umsatz" } else { "Umsätze" }, k.name),
                    "frage_de": if vorgelegt == 1 {
                        format!("Ein Umsatz dieser Datei gleicht einem schon eingelesenen Umsatz von {}. Ist es eine neue Zahlung? Bis zu deiner Entscheidung wird er weder gebucht noch gezählt.{hinweise}", k.name)
                    } else {
                        format!("{vorgelegt} Umsätze dieser Datei gleichen schon eingelesenen Umsätzen von {}. Sind es neue Zahlungen? Entscheide je Umsatz; bis dahin werden sie weder gebucht noch gezählt.{hinweise}", k.name)
                    },
                    "frage_en": format!("{vorgelegt} lines of this file equal lines of {} read already. Are they new payments? Decide per line; until then they are neither booked nor counted.", k.name),
                }),
            )
            .await?,
        );
        ctx.warn(
            "zeilen_vorgelegt",
            &format!("{vorgelegt} lines equal lines read already and wait for your decision (bank_transaction.decide_held_back)."),
            &if vorgelegt == 1 {
                "Ein Umsatz gleicht einem schon eingelesenen und wartet auf deine Entscheidung in der Rückfrage im Eingang.".to_string()
            } else {
                format!("{vorgelegt} Umsätze gleichen schon eingelesenen und warten auf deine Entscheidung in der Rückfrage im Eingang.")
            },
        );
    }
    let offen = einordnung.datum_offen.len();
    if offen > 0 {
        let s = a.salden.expect("an undated line comes with balances");
        let zeilen = vorlegen(&a, &einordnung.datum_offen);
        let bezug =
            serde_json::json!({ "bankkonto_id": k.bankkonto_id, "einlieferung_id": einlieferung, "beleg_id": beleg });
        if a.anfangsdatum_fehlt {
            rueckfrage_ids.push(anfangsdatum_rueckfrage(ctx, k, bezug, zeilen, s.ende.datum).await?);
        } else {
            let von = s.anfang.datum.succ_opt().unwrap_or(s.anfang.datum);
            rueckfrage_ids.push(buchungstag_rueckfrage(ctx, k, bezug, zeilen, von, s.ende.datum).await?);
        }
    }
    if a.salden.is_none() {
        let eintrag = serde_json::json!([{
            "einlieferung_id": einlieferung,
            "von": a.zeilen.iter().map(|z| z.buchungstag).min(),
            "bis": a.zeilen.iter().map(|z| z.buchungstag).max(),
        }]);
        sqlx::query("update bankkonto set saldo_offen = saldo_offen || $2, geaendert_am = $3 where id = $1")
            .bind(k.bankkonto_id)
            .bind(eintrag)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        ctx.warn(
            "saldo_nicht_geprueft",
            "The file names no balance: its lines are read without a balance check. Enter the closing balance of the statement to complete the check (bank_import.check_balance).",
            "Die Datei nennt keinen Saldo: Die Umsätze daraus sind ohne Saldenprobe eingelesen. Trag den Schlusssaldo des Kontoauszugs ein, damit die Prüfung abgeschlossen wird.",
        );
    }
    let bekannt_n = a.zeilen.len() - neu.len() - vorgelegt - offen;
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
        zeilen_vorgelegt: vorgelegt,
        zeilen_gepaart: einordnung.gepaart,
        anfangssaldo: a.salden.map(|s| s.anfang),
        endsaldo: a.salden.map(|s| s.ende),
        saldo: bankkonto(ctx, k.bankkonto_id).await?.saldo,
        umsatz_ids: neu,
        rueckfrage_ids,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DateiImport {
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Uuid,
    /// The file, base64. Not written to the Command-Log.
    #[schemars(extend("contentEncoding" = "base64"))]
    #[serde(rename = "content")]
    pub inhalt: String,
    /// For a CSV file; remembered on the Bankkonto when the import succeeds.
    #[serde(default)]
    #[serde(rename = "profile_id")]
    pub profil_id: Option<Uuid>,
    /// The encoding of an MT940 file, which the format does not fix (default: UTF-8 if valid, else ISO 8859-1).
    #[serde(default)]
    #[serde(rename = "encoding", alias = "kodierung")]
    pub kodierung: Option<bankformat::Kodierung>,
    /// For a CSV file without profile_id: the answers to the questions of bank_file.recognize (the
    /// column of a field, the date format). Without them a file with open questions is refused.
    #[serde(default)]
    pub answers: bankformat::Antworten,
    /// Confirms the headings of this file for a saved profile that names none: they are saved in the
    /// profile (a profile without a header row is saved as such), then the file is read.
    #[serde(default)]
    pub ueberschriften_uebernehmen: bool,
    /// For a CSV file without a balance column: the closing balance of the statement, which
    /// completes the balance check at once (a file that does not lead to it is refused).
    #[serde(default)]
    #[serde(rename = "closing_balance", alias = "endsaldo")]
    pub endsaldo: Option<Betrag>,
    /// An account in another currency: documented rates or euro amounts of single lines; the
    /// other lines take the ECB reference rate of their booking day.
    #[serde(default)]
    pub kurse: Vec<KursAngabe>,
}

pub struct BankdateiImportieren;

impl Command for BankdateiImportieren {
    const NAME: &'static str = "bank_file.import";
    const DESCRIPTION: &'static str = "Import a bank statement file (camt.053.001.08, MT940, CSV with a mapping profile) into a Bankkonto: kept unchanged as a Beleg, known lines skipped, refused as a whole when its opening balance does not continue the lines held.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const SECRET: &'static [&'static str] = &["content"];
    /// A debit that pays a rate of a recurring expense is linked and the rate booked (abgleich::nach_import).
    const BOOKS_BELEGE: bool = true;
    type Payload = DateiImport;
    type Output = Import;
    async fn replayed(out: serde_json::Value, ctx: &mut Ctx) -> Result<serde_json::Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnzeilen(ctx, out).await
    }
    async fn handle(p: DateiImport, ctx: &mut Ctx) -> Result<Import, Error> {
        mit_betrieb(ctx).await?;
        let k = bankkonto(ctx, p.bankkonto_id).await?;
        let bytes = datei_bytes(ctx, &p.inhalt)?;
        // A CSV file without a chosen profile: the saved profile that reads it, else the one
        // proposed from it, once every question is answered (saved after the import).
        let mut merken = p.profil_id;
        let mut neu: Option<Profil> = None;
        let profil_id = match p.profil_id {
            None if !p.ueberschriften_uebernehmen && bankformat::ist_csv(&bytes) => {
                let e = spalten_erkennen(ctx, &k, &bytes, &p.answers).await?;
                if let Some(q) = e.erkennung.fragen.first() {
                    let (en, de) = frage_text(q);
                    return Err(validation(
                        format!("the columns of this file are not certain: {en}"),
                        format!("Bei dieser Datei ist eine Spalte nicht sicher: {de}"),
                    )
                    .next("Answer with answers (bank_file.recognize shows every question), or give a profile_id.")
                    .next_de("Wähle die Spalte beim Import; oder gib ein Zuordnungsprofil an."));
                }
                merken = e.profil_id;
                if e.profil_id.is_none() {
                    neu = Some(e.erkennung.profil);
                }
                e.profil_id
            }
            x => x.or(k.profil_id),
        };
        let mut pr = match (profil_id, &neu) {
            (Some(id), _) => Some(profil(ctx, id).await?.profil),
            (None, Some(x)) => Some(x.clone()),
            (None, None) => None,
        };
        // A profile saved before headings were required takes them from a file once, confirmed.
        if let (Some(id), Some(x)) = (profil_id, pr.as_mut())
            && p.ueberschriften_uebernehmen
            && x.ueberschriften.is_none()
            && !x.ohne_ueberschriften
            && id != BEISPIEL_ID
        {
            match x.kopfzeilen {
                0 => x.ohne_ueberschriften = true,
                _ => x.ueberschriften = bankformat::ueberschriften_lesen(&bytes, x),
            }
            x.pruefen()?;
            sqlx::query("update bankprofil set profil = $2, geaendert_am = $3 where id = $1")
                .bind(id)
                .bind(json(&*x)?)
                .bind(ctx.now)
                .execute(ctx.db())
                .await?;
            ctx.warn(
                "headings_adopted",
                "The headings of this file are saved in the mapping profile.",
                "Die Überschriften dieser Datei sind im Zuordnungsprofil gespeichert.",
            );
        }
        let mut a = bankformat::ein_auszug(bankformat::lesen(&bytes, pr.as_ref(), p.kodierung)?)?;
        if let Some(e) = p.endsaldo {
            // A file with balances: the closing balance is an extra check.
            match a.salden {
                Some(s) if s.ende.betrag != e => {
                    return Err(validation(
                        format!("the file closes with {}, closing_balance says {e}", s.ende.betrag),
                        format!("Die Datei schließt mit {}, angegeben ist {}.", DE.eur(s.ende.betrag), DE.eur(e)),
                    )
                    .next("Check the account and the period of the file; without closing_balance the file's own balances are checked.")
                    .next_de("Prüfe Konto und Zeitraum der Datei; ohne Angabe gelten die Salden der Datei."));
                }
                Some(_) => {}
                None => bankformat::mit_endsaldo(&mut a, e),
            }
        }
        let medientyp = match a.format {
            "camt.053.001.08" => "application/xml",
            "csv" => "text/csv",
            _ => "text/plain",
        };
        let out = einspielen(ctx, &k, a, bytes, medientyp, "datei_import", &p.kurse, None).await?;
        if let Some(x) = neu.filter(|_| out.format == "csv") {
            let id = Uuid::new_v4();
            sqlx::query(
                "insert into bankprofil (mandant_id, id, name, profil, geaendert_am) values ($1, $2, $3, $4, $5)",
            )
            .bind(ctx.target.id())
            .bind(id)
            .bind(format!("{} (CSV)", k.name))
            .bind(json(&x)?)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
            merken = Some(id);
        }
        if let Some(id) = merken.filter(|_| out.format == "csv") {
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
    #[serde(rename = "posting_date", alias = "buchungstag")]
    pub buchungstag: NaiveDate,
    #[serde(default)]
    #[serde(rename = "value_date", alias = "valuta")]
    pub valuta: Option<NaiveDate>,
    /// Credit positive, debit negative.
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub iban: Option<String>,
    #[serde(default)]
    #[serde(rename = "remittance_info", alias = "verwendungszweck")]
    pub verwendungszweck: Option<String>,
    #[serde(default)]
    #[serde(rename = "bank_reference", alias = "bankreferenz")]
    pub bankreferenz: Option<String>,
    /// The end-to-end reference the payer gave; the Abgleich matches it before the reference text.
    #[serde(default)]
    pub ende_zu_ende_referenz: Option<String>,
    /// A returned payment: the reason the bank gives (such as a SEPA reason code).
    #[serde(default)]
    pub return_reason: Option<String>,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Lieferung {
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Uuid,
    /// Both balances, or neither: lines without balances are read without a balance check
    /// (warning `saldo_nicht_geprueft`), as a file without balances.
    #[serde(default, rename = "opening_balance", alias = "anfangssaldo")]
    pub anfangssaldo: Option<Saldo>,
    #[serde(default, rename = "closing_balance", alias = "endsaldo")]
    pub endsaldo: Option<Saldo>,
    pub umsaetze: Vec<UmsatzEingabe>,
    /// `fetch`: read from the bank by a sync; a line without bank reference equal to
    /// held lines on booking day, amount and counterparty is paired silently, counted in
    /// `rows_paired`. Default `api`.
    #[serde(default, skip_serializing_if = "DeliverySource::is_api")]
    pub source: DeliverySource,
    /// Lines booked before it are stored and deduplicated but open no Vorgang.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bookkeeping_start: Option<NaiveDate>,
}

/// Where delivered lines come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeliverySource {
    #[default]
    Api,
    Fetch,
}

impl DeliverySource {
    fn is_api(&self) -> bool {
        *self == DeliverySource::Api
    }
}

pub struct BankumsaetzeEinliefern;

impl Command for BankumsaetzeEinliefern {
    const NAME: &'static str = "bank_transaction.deliver";
    const DESCRIPTION: &'static str = "Deliver Bankumsätze through the API with the opening and closing balance of the range; checked like a file (known lines, continuity) and kept as a Beleg. Send an Idempotency-Key.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = Lieferung;
    type Output = Import;
    async fn replayed(out: serde_json::Value, ctx: &mut Ctx) -> Result<serde_json::Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnzeilen(ctx, out).await
    }
    async fn handle(p: Lieferung, ctx: &mut Ctx) -> Result<Import, Error> {
        mit_betrieb(ctx).await?;
        let k = bankkonto(ctx, p.bankkonto_id).await?;
        let salden = match (p.anfangssaldo, p.endsaldo) {
            (Some(anfang), Some(ende)) => Some(bankformat::Salden { anfang, ende }),
            (None, None) => None,
            _ => {
                return Err(validation(
                    "give both opening_balance and closing_balance, or neither",
                    "Gib Anfangs- und Schlusssaldo an oder keinen von beiden.",
                ));
            }
        };
        let mut zeilen = vec![];
        for u in &p.umsaetze {
            if u.betrag.round_dp(2) != u.betrag {
                return Err(validation(
                    format!("the amount {} has more than two decimals", u.betrag),
                    format!("Der Betrag {} hat mehr als zwei Nachkommastellen.", u.betrag),
                ));
            }
            let t = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
            zeilen.push(Line {
                buchungstag: u.buchungstag,
                valuta: u.valuta,
                betrag: u.betrag,
                name: t(&u.name),
                iban: t(&u.iban),
                verwendungszweck: t(&u.verwendungszweck).unwrap_or_default(),
                bankreferenz: t(&u.bankreferenz),
                ende_zu_ende_referenz: t(&u.ende_zu_ende_referenz),
                return_reason: t(&u.return_reason),
                ..Default::default()
            });
        }
        // The delivery itself is the Beleg: stored as the JSON it arrived as.
        let datei = serde_json::to_vec_pretty(&p).map_err(internal)?;
        let a = Auszug {
            waehrung: None,
            format: "api",
            iban: None,
            konto: None,
            nummer: None,
            salden,
            anfangsdatum_fehlt: false,
            zeilen,
            abgerufen: p.source == DeliverySource::Fetch,
        };
        einspielen(ctx, &k, a, datei, "application/json", "api", &[], p.bookkeeping_start).await
    }
}

// ---------- Rückfragen of an import ----------

/// The open Rückfrage of an import, of the kind `art`, with its bezug.
async fn import_rueckfrage(ctx: &mut Ctx, id: Uuid, art: &str) -> Result<(Uuid, serde_json::Value), Error> {
    let (vorgang, a, _) = crate::eingang::offene_rueckfrage(ctx, id).await?;
    if a != art {
        return Err(validation(
            format!("this Rückfrage is of the kind {a}, not {art}"),
            format!("Diese Rückfrage ist von der Art {a}, nicht {art}."),
        ));
    }
    let bezug: Option<serde_json::Value> = sqlx::query_scalar("select bezug from rueckfrage where id = $1")
        .bind(id)
        .fetch_one(ctx.db())
        .await?;
    Ok((vorgang, bezug.unwrap_or_default()))
}

async fn import_rueckfrage_schliessen(ctx: &mut Ctx, id: Uuid, vorgang: Uuid, antwort: &str) -> Result<(), Error> {
    sqlx::query("update rueckfrage set zustand = 'beantwortet', antwort = $2, beantwortet_am = $3 where id = $1")
        .bind(id)
        .bind(antwort)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    crate::eingang::erledigen(ctx, vorgang, "rueckfrage_beantwortet", None).await
}

fn uuid_aus(b: &serde_json::Value, k: &str) -> Result<Uuid, Error> {
    b[k].as_str()
        .and_then(|x| x.parse().ok())
        .ok_or_else(|| internal(format!("bezug without {k}")))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaldoPruefung {
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Uuid,
    /// The import without balances (`saldo_nicht_geprueft` of the Bankkonto).
    #[serde(rename = "delivery_id")]
    pub einlieferung_id: Uuid,
    /// The closing balance the bank statement states for the file's last booking day.
    #[serde(rename = "closing_balance", alias = "endsaldo")]
    pub endsaldo: Betrag,
}

pub struct BankimportSaldoPruefen;

impl Command for BankimportSaldoPruefen {
    const NAME: &'static str = "bank_import.check_balance";
    const DESCRIPTION: &'static str = "Complete the balance check of a file imported without balances (saldo_nicht_geprueft on the Bankkonto): the closing balance of the statement must equal the opening balance of the Bankkonto plus every line held up to the file's last booking day, else refused.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = SaldoPruefung;
    type Output = Bankkonto;
    async fn handle(p: SaldoPruefung, ctx: &mut Ctx) -> Result<Bankkonto, Error> {
        mit_betrieb(ctx).await?;
        let k = bankkonto(ctx, p.bankkonto_id).await?;
        let bis = k
            .saldo_nicht_geprueft
            .iter()
            .find(|o| o.einlieferung_id == p.einlieferung_id)
            .ok_or_else(|| not_found("Saldenprüfung", "Diese offene Saldenprüfung"))?
            .bis;
        let summe: Option<Betrag> = sqlx::query_scalar(
            "select sum(coalesce(betrag_waehrung, betrag)) from bankumsatz where bankkonto_id = $1 and ($2::date is null or buchungstag <= $2)",
        )
        .bind(k.bankkonto_id)
        .bind(bis)
        .fetch_one(ctx.db())
        .await?;
        let warten: Betrag = wartend(ctx, k.bankkonto_id)
            .await?
            .iter()
            .filter(|g| !g.offen && bis.is_none_or(|b| g.buchungstag <= b))
            .map(|g| g.betrag)
            .sum();
        let gehalten = k.anfangssaldo + summe.unwrap_or_default() + warten;
        let tag = bis.map(|b| b.to_string()).unwrap_or_default();
        let tag_de = bis.map(|b| DE.tag(b)).unwrap_or_default();
        if gehalten != p.endsaldo {
            let d = p.endsaldo - gehalten;
            return Err(konflikt(
                format!("the lines held up to {tag} lead to {gehalten}, the statement closes with {}, {d} apart; the balance check is not complete", p.endsaldo),
                format!(
                    "Die vorhandenen Umsätze bis zum {tag_de} führen zu {}, der Kontoauszug schließt mit {}, {} Abstand; die Saldenprobe ist nicht abgeschlossen.",
                    DE.eur(gehalten),
                    DE.eur(p.endsaldo),
                    DE.eur(d)
                ),
            )
            .next(format!("Compare the Bankumsätze up to {tag} with the statement (bank_transaction.list): a line is missing or too many."))
            .next_de(format!("Vergleiche die Bankumsätze bis zum {tag_de} mit dem Kontoauszug: ein Umsatz fehlt oder ist zu viel.")));
        }
        sqlx::query(
            "update bankkonto set saldo_offen = coalesce((select jsonb_agg(e) from jsonb_array_elements(saldo_offen) e
               where e->>'einlieferung_id' <> $2), '[]'), geaendert_am = $3 where id = $1",
        )
        .bind(k.bankkonto_id)
        .bind(p.einlieferung_id.to_string())
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        bankkonto(ctx, k.bankkonto_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Datierung {
    pub nr: u32,
    /// A day of the statement, from the day after its opening balance to its closing balance.
    #[serde(rename = "posting_date", alias = "buchungstag")]
    pub buchungstag: NaiveDate,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuchungstagFestlegung {
    /// The Rückfrage `buchungstag_fehlt` of the import.
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
    /// One booking day per line of the Rückfrage.
    #[serde(rename = "rows")]
    pub zeilen: Vec<Datierung>,
}

pub struct BankumsaetzeBuchungstagFestlegen;

impl Command for BankumsaetzeBuchungstagFestlegen {
    const NAME: &'static str = "bank_transaction.set_posting_date";
    const DESCRIPTION: &'static str = "Answer the question buchungstag_fehlt of an MT940 import over several days: the booking day of each line that names none (a day of the statement); the lines are booked then.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = BuchungstagFestlegung;
    type Output = VorgelegtEntschieden;
    async fn replayed(out: serde_json::Value, ctx: &mut Ctx) -> Result<serde_json::Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnzeilen(ctx, out).await
    }
    async fn handle(p: BuchungstagFestlegung, ctx: &mut Ctx) -> Result<VorgelegtEntschieden, Error> {
        mit_betrieb(ctx).await?;
        let (vorgang, b) = import_rueckfrage(ctx, p.rueckfrage_id, "buchungstag_fehlt").await?;
        let zeilen: Vec<VorgelegteZeile> = serde_json::from_value(b["zeilen"].clone()).map_err(internal)?;
        jede_einmal(&zeilen, p.zeilen.iter().map(|z| z.nr))?;
        let tag = |k: &str| b[k].as_str().and_then(|x| x.parse::<NaiveDate>().ok());
        let (von, bis) = (tag("von"), tag("bis"));
        if let Some(d) = p
            .zeilen
            .iter()
            .find(|d| Some(d.buchungstag) < von || Some(d.buchungstag) > bis)
        {
            let (v, s) = (
                von.map(|x| x.to_string()).unwrap_or_default(),
                bis.map(|x| x.to_string()).unwrap_or_default(),
            );
            return Err(validation(
                format!("{} is no day of the statement ({v} to {s})", d.buchungstag),
                format!(
                    "{} ist kein Tag des Auszugs ({} bis {}).",
                    DE.tag(d.buchungstag),
                    von.map(|x| DE.tag(x)).unwrap_or_default(),
                    bis.map(|x| DE.tag(x)).unwrap_or_default()
                ),
            ));
        }
        let mut neu = vec![];
        for d in &p.zeilen {
            let mut v = zeilen.iter().find(|z| z.nr == d.nr).expect("checked").clone();
            v.buchungstag = Some(d.buchungstag);
            neu.push(vorgelegte_buchen(ctx, &b, &v).await?);
        }
        nach_entscheidung(ctx, &b, &neu).await?;
        import_rueckfrage_schliessen(ctx, p.rueckfrage_id, vorgang, "datiert").await?;
        Ok(VorgelegtEntschieden {
            rueckfrage_id: p.rueckfrage_id,
            umsatz_ids: neu,
            rueckfrage_ids: vec![],
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnfangsdatumFestlegung {
    /// The Rückfrage `anfangsdatum_fehlt` of the import.
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
    /// The day of the opening balance: the statement runs from the day after it.
    #[serde(rename = "date")]
    pub datum: NaiveDate,
}

pub struct BankimportAnfangsdatumFestlegen;

impl Command for BankimportAnfangsdatumFestlegen {
    const NAME: &'static str = "bank_import.set_start_date";
    const DESCRIPTION: &'static str = "Answer the question anfangsdatum_fehlt of an MT940 import whose opening balance has no date: the day of the opening balance. Lines with a booking day (month and day) are booked in the one year it fits; lines without one follow the rule of a statement without booking day (one booking day: the closing day; else one question buchungstag_fehlt).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = AnfangsdatumFestlegung;
    type Output = VorgelegtEntschieden;
    async fn replayed(out: serde_json::Value, ctx: &mut Ctx) -> Result<serde_json::Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnzeilen(ctx, out).await
    }
    async fn handle(p: AnfangsdatumFestlegung, ctx: &mut Ctx) -> Result<VorgelegtEntschieden, Error> {
        mit_betrieb(ctx).await?;
        let (vorgang, b) = import_rueckfrage(ctx, p.rueckfrage_id, "anfangsdatum_fehlt").await?;
        let zeilen: Vec<VorgelegteZeile> = serde_json::from_value(b["zeilen"].clone()).map_err(internal)?;
        let bis: NaiveDate = b["bis"]
            .as_str()
            .and_then(|x| x.parse().ok())
            .ok_or_else(|| internal("bezug without bis"))?;
        if p.datum > bis {
            return Err(validation(
                format!("the opening balance lies on or before the closing balance of {bis}"),
                format!(
                    "Der Anfangssaldo liegt am oder vor dem Schlusssaldo vom {}.",
                    DE.tag(bis)
                ),
            ));
        }
        // Closed first: its lines leave the balance as they are booked or held anew.
        import_rueckfrage_schliessen(ctx, p.rueckfrage_id, vorgang, "datiert").await?;
        let k = bankkonto(ctx, uuid_aus(&b, "bankkonto_id")?).await?;
        let (mut neu, mut warten) = (vec![], vec![]);
        for v in &zeilen {
            let mut z = v.zeile();
            bankformat::datieren(&mut z, p.datum, bis);
            if z.buchungstag_offen {
                warten.push(VorgelegteZeile {
                    nr: warten.len() as u32 + 1,
                    ..v.clone()
                });
            } else {
                let v = VorgelegteZeile {
                    buchungstag: Some(z.buchungstag),
                    ..v.clone()
                };
                neu.push(vorgelegte_buchen(ctx, &b, &v).await?);
            }
        }
        nach_entscheidung(ctx, &b, &neu).await?;
        let mut rueckfrage_ids = vec![];
        if !warten.is_empty() {
            let bezug = serde_json::json!({ "bankkonto_id": b["bankkonto_id"], "einlieferung_id": b["einlieferung_id"], "beleg_id": b["beleg_id"] });
            let von = p.datum.succ_opt().unwrap_or(p.datum);
            rueckfrage_ids.push(buchungstag_rueckfrage(ctx, &k, bezug, warten, von, bis).await?);
        }
        Ok(VorgelegtEntschieden {
            rueckfrage_id: p.rueckfrage_id,
            umsatz_ids: neu,
            rueckfrage_ids,
        })
    }
}

/// Every line of a Rückfrage answered once.
fn jede_einmal(zeilen: &[VorgelegteZeile], nr: impl Iterator<Item = u32>) -> Result<(), Error> {
    let mut gegeben: Vec<u32> = nr.collect();
    gegeben.sort_unstable();
    if gegeben != zeilen.iter().map(|z| z.nr).collect::<Vec<_>>() {
        let alle: Vec<String> = zeilen.iter().map(|z| z.nr.to_string()).collect();
        return Err(validation(
            format!("answer each line once: nr {}", alle.join(", ")),
            format!("Beantworte jeden Umsatz genau einmal: Nr. {}", alle.join(", ")),
        ));
    }
    Ok(())
}

/// Books a held-back line of an import; the next rank among the equal lines of its day keeps the
/// line id unique.
async fn vorgelegte_buchen(ctx: &mut Ctx, b: &serde_json::Value, v: &VorgelegteZeile) -> Result<Uuid, Error> {
    let (k, einlieferung, beleg) = (
        uuid_aus(b, "bankkonto_id")?,
        uuid_aus(b, "einlieferung_id")?,
        uuid_aus(b, "beleg_id")?,
    );
    let tag = v.buchungstag.ok_or_else(|| internal("a line without booking day"))?;
    let mut rang = 1;
    let line_id = loop {
        let x = line_id(tag, v.betrag, &v.verwendungszweck, rang);
        let da: bool =
            sqlx::query_scalar("select exists(select 1 from bankumsatz where bankkonto_id = $1 and kennung = $2)")
                .bind(k)
                .bind(&x)
                .fetch_one(ctx.db())
                .await?;
        if !da {
            break x;
        }
        rang += 1;
    };
    let z = Line {
        buchungstag: tag,
        ..v.zeile()
    };
    umsatz_einfuegen(ctx, k, einlieferung, beleg, v.position, &z, &line_id, None).await
}

async fn nach_entscheidung(ctx: &mut Ctx, b: &serde_json::Value, neu: &[Uuid]) -> Result<(), Error> {
    crate::abgleich::nach_import(ctx, neu).await?;
    if !neu.is_empty() {
        ctx.emit(
            "bank_transaction.received",
            serde_json::json!({ "bankkonto_id": b["bankkonto_id"], "anzahl": neu.len() }),
        );
    }
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZeileEntscheidung {
    pub nr: u32,
    /// true: a payment of its own, booked now; false: the same line again, dropped.
    pub uebernehmen: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VorgelegtEntscheidung {
    /// The Rückfrage `bankumsaetze_vorgelegt` of the import.
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
    /// One answer per line of the Rückfrage.
    #[serde(rename = "rows")]
    pub zeilen: Vec<ZeileEntscheidung>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct VorgelegtEntschieden {
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Uuid,
    #[serde(rename = "bank_transaction_ids", alias = "umsatz_ids")]
    pub umsatz_ids: Vec<Uuid>,
    /// Further Rückfragen the answer opened (lines still without booking day).
    #[serde(rename = "question_ids")]
    pub rueckfrage_ids: Vec<Uuid>,
}

pub struct BankumsaetzeVorgelegtEntscheiden;

impl Command for BankumsaetzeVorgelegtEntscheiden {
    const NAME: &'static str = "bank_transaction.decide_held_back";
    const DESCRIPTION: &'static str = "Answer the question bankumsaetze_vorgelegt of an import without balances: per held-back line whether it is a payment of its own (booked now) or the same line again (dropped). Every line of the question needs an answer.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const BOOKS_BELEGE: bool = true;
    type Payload = VorgelegtEntscheidung;
    type Output = VorgelegtEntschieden;
    async fn replayed(out: serde_json::Value, ctx: &mut Ctx) -> Result<serde_json::Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnzeilen(ctx, out).await
    }
    async fn handle(p: VorgelegtEntscheidung, ctx: &mut Ctx) -> Result<VorgelegtEntschieden, Error> {
        mit_betrieb(ctx).await?;
        let (vorgang, b) = import_rueckfrage(ctx, p.rueckfrage_id, "bankumsaetze_vorgelegt").await?;
        let zeilen: Vec<VorgelegteZeile> = serde_json::from_value(b["zeilen"].clone()).map_err(internal)?;
        jede_einmal(&zeilen, p.zeilen.iter().map(|z| z.nr))?;
        let mut neu = vec![];
        for e in p.zeilen.iter().filter(|e| e.uebernehmen) {
            let v = zeilen.iter().find(|z| z.nr == e.nr).expect("checked");
            neu.push(match v.bank_transaction_id {
                Some(id) => crate::bank_dedup::aufheben_falls_markiert(ctx, id).await?,
                None => vorgelegte_buchen(ctx, &b, v).await?,
            });
        }
        nach_entscheidung(ctx, &b, &neu).await?;
        // The answer per line stays with the Rückfrage, so the Vorgang shows what was decided.
        let entschieden: Vec<VorgelegteZeile> = zeilen
            .into_iter()
            .map(|z| VorgelegteZeile {
                uebernommen: p.zeilen.iter().find(|e| e.nr == z.nr).map(|e| e.uebernehmen),
                ..z
            })
            .collect();
        sqlx::query("update rueckfrage set bezug = bezug || jsonb_build_object('zeilen', $2::jsonb) where id = $1")
            .bind(p.rueckfrage_id)
            .bind(serde_json::json!(entschieden))
            .execute(ctx.db())
            .await?;
        import_rueckfrage_schliessen(ctx, p.rueckfrage_id, vorgang, "entschieden").await?;
        Ok(VorgelegtEntschieden {
            rueckfrage_id: p.rueckfrage_id,
            umsatz_ids: neu,
            rueckfrage_ids: vec![],
        })
    }
}

// ---------- reading ----------

/// The statement entry of a batch item: the bank's reference and the entry's total.
#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "BankEintrag")]
pub struct Eintrag {
    #[serde(rename = "bank_reference", alias = "bankreferenz")]
    pub bankreferenz: Option<String>,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Bankumsatz {
    /// For an item of a batch entry: the entry it belongs to (its items show as one entry).
    pub eintrag: Option<Eintrag>,
    /// The end-to-end reference the payer gave (camt EndToEndId, MT940 EREF+).
    pub ende_zu_ende_referenz: Option<String>,
    /// A returned payment: the reason the bank gives (camt RtrInf).
    pub return_reason: Option<String>,
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Uuid,
    #[serde(rename = "delivery_id")]
    pub einlieferung_id: Uuid,
    pub beleg_id: Uuid,
    /// The line's place in its file.
    pub position: i32,
    #[serde(rename = "posting_date", alias = "buchungstag")]
    pub buchungstag: NaiveDate,
    #[serde(rename = "value_date", alias = "valuta")]
    pub valuta: Option<NaiveDate>,
    /// Credit positive, debit negative.
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    /// Of the other side.
    pub name: Option<String>,
    /// Of the other side.
    pub iban: Option<String>,
    #[serde(rename = "remittance_info", alias = "verwendungszweck")]
    pub verwendungszweck: String,
    #[serde(rename = "bank_reference", alias = "bankreferenz")]
    pub bankreferenz: Option<String>,
    /// A line of an account in another currency: its amount there and how the euro amount
    /// (`betrag`) came about.
    pub fremd: Option<Fremd>,
    /// The amount the statement names in the currency the payment was made in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original: Option<bankformat::Original>,
}

/// The currency side of a line of an account in another currency.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Fremd {
    #[serde(rename = "currency", alias = "waehrung")]
    pub waehrung: String,
    /// Credit positive, debit negative, in the currency of the account.
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    /// Units of the currency per euro.
    #[serde(rename = "exchange_rate")]
    pub kurs: Betrag,
    /// ezb (reference rate of the ECB), umtausch (the euro amount actually charged), angabe (the
    /// rate the bank stated, given by a person).
    pub kursquelle: String,
    pub kurstag: NaiveDate,
}

pub(crate) const UMSAETZE: Spalten = Spalten {
    text: &["name", "remittance_info", "iban"],
    datum: Some("posting_date"),
    kategorien: &["bank_account_id", "state"],
    sortierbar: &["posting_date", "amount", "position"],
    csv: Some(&[
        "posting_date",
        "value_date",
        "amount",
        "name",
        "iban",
        "remittance_info",
        "bank_reference",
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
    Option<String>,
    Option<Betrag>,
    Option<serde_json::Value>,
    Option<String>,
);

/// Every Bankumsatz of the Mandant, oldest first.
pub(crate) async fn umsaetze(ctx: &mut Ctx) -> Result<Vec<Bankumsatz>, Error> {
    let rows: Vec<UmsatzRow> = sqlx::query_as(
        "select u.id, u.bankkonto_id, u.einlieferung_id, u.beleg_id, u.position, u.buchungstag, u.valuta, u.betrag,
               u.name, u.iban, u.verwendungszweck, u.bankreferenz, u.ende_zu_ende_referenz, u.eintrag_betrag,
               jsonb_build_object('original', u.original, 'fremd',
                 case when u.waehrung is null then null else jsonb_build_object('waehrung', u.waehrung, 'amount', u.betrag_waehrung::text,
                 'exchange_rate', u.kurs::text, 'kursquelle', u.kursquelle, 'kurstag', u.kurstag) end),
               u.return_reason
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
                ende_zu_ende_referenz,
                eintrag_betrag,
                currency,
                return_reason,
            )| Bankumsatz {
                return_reason,
                original: currency
                    .as_ref()
                    .and_then(|f| serde_json::from_value(f["original"].clone()).ok()),
                fremd: currency.and_then(|f| serde_json::from_value(f["fremd"].clone()).ok()),
                eintrag: eintrag_betrag.map(|betrag| Eintrag {
                    bankreferenz: bankreferenz.clone(),
                    betrag,
                }),
                ende_zu_ende_referenz,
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

#[cfg(test)]
mod tests {
    /// Security review od224 (2): a non-ASCII IBAN or BIC is a refusal, never a panic on a byte
    /// slice; the check digits decide, and a BIC is 8 or 11 letters and digits.
    #[test]
    fn iban_and_bic_refuse_without_panic() {
        // Built at runtime: the synthetic example account of the IBAN standard.
        let konto = ["3704", "0044", "0532", "0130", "00"].concat();
        let ok = format!("DE89{konto}");
        for s in [
            format!("ＤＥ89{konto}"),
            format!("DÉ89{konto}"),
            "ÄÖ".to_string(),
            format!("DE88{konto}"),
        ] {
            assert!(super::iban_gueltig(&s, "IBAN").is_err(), "{s}");
            assert!(super::iban(&s).is_err() || s.is_ascii(), "{s}");
        }
        assert_eq!(super::iban_gueltig(&format!("DE89 {konto}"), "IBAN").unwrap(), ok);
        assert!(super::bic_gueltig("COBADEFFXXX").is_ok() && super::bic_gueltig("COBADEFF").is_ok());
        assert!(super::bic_gueltig("COBADE").is_err() && super::bic_gueltig("ＣOBADEFF").is_err());
    }

    use super::*;

    fn camt(stmt: &str) -> Auszug {
        let x = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Document xmlns="{}"><BkToCstmrStmt><GrpHdr><MsgId>M</MsgId><CreDtTm>2027-02-01T20:00:00+01:00</CreDtTm></GrpHdr><Stmt><Id>S</Id><ElctrncSeqNb>3</ElctrncSeqNb><Acct><Id><Othr><Id>MUSTERKONTO-9</Id></Othr></Id><Ccy>EUR</Ccy></Acct>{stmt}</Stmt></BkToCstmrStmt></Document>"#,
            bankformat::CAMT_053_08
        );
        bankformat::ein_auszug(bankformat::lesen(x.as_bytes(), None, None).unwrap()).unwrap()
    }

    fn bal(cd: &str, b: &str) -> String {
        format!(
            r#"<Bal><Tp><CdOrPrtry><Cd>{cd}</Cd></CdOrPrtry></Tp><Amt Ccy="EUR">{b}</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>2027-02-01</Dt></Dt></Bal>"#
        )
    }

    /// A batch entry with three items of 50.00, 50.00 and 150.00 (one statement entry, reference R-7).
    fn sammler(zweck: &str) -> String {
        let tx = |b: &str| {
            format!(
                r#"<TxDtls><Amt Ccy="EUR">{b}</Amt><CdtDbtInd>CRDT</CdtDbtInd><RmtInf><Ustrd>{zweck}</Ustrd></RmtInf></TxDtls>"#
            )
        };
        format!(
            r#"<Ntry><Amt Ccy="EUR">250.00</Amt><CdtDbtInd>CRDT</CdtDbtInd><Sts><Cd>BOOK</Cd></Sts><BookgDt><Dt>2027-02-01</Dt></BookgDt><AcctSvcrRef>R-7</AcctSvcrRef><NtryDtls>{}{}{}</NtryDtls></Ntry>"#,
            tx("50.00"),
            tx("50.00"),
            tx("150.00")
        )
    }

    fn halten(a: &Auszug) -> Vec<Gehalten> {
        a.zeilen
            .iter()
            .zip(line_ids(&a.zeilen))
            .map(|(z, line_id)| Gehalten {
                buchungstag: z.buchungstag,
                betrag: z.betrag,
                line_id,
                bankreferenz: z.bankreferenz.clone(),
                name: z.name.clone(),
                iban: z.iban.clone(),
                text: z.verwendungszweck.clone(),
                aus_datei: a.format != "api",
                // The statement held is one delivery: its days are the period it covers.
                einlieferung: Some(Uuid::nil()),
                ..Default::default()
            })
            .collect()
    }

    /// The items of one batch entry (one Bankumsatz each, ADR 0027): the entry counts once in the
    /// balance with its total, every item carries the entry's one reference, and a second import of
    /// the entry is recognised at that reference even when the reference text differs. That the
    /// items must add up to the entry is case bank-camt-005 of the ported catalog.
    #[test]
    fn batch_items_count_once_and_are_known_by_the_entry_reference() {
        let a = camt(&format!(
            "{}{}{}",
            bal("OPBD", "1000.00"),
            bal("CLBD", "1250.00"),
            sammler("Rechnung A")
        ));
        assert_eq!(a.zeilen.len(), 3);
        assert_eq!(a.zeilen.iter().map(|z| z.betrag).sum::<Betrag>(), Betrag::new(25000, 2));
        assert!(a.zeilen.iter().all(|z| z.bankreferenz.as_deref() == Some("R-7")));
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        let erst = einordnen(Betrag::new(100000, 2), d("2027-02-01"), &[], &a).unwrap();
        assert_eq!(erst.neu, [0, 1, 2]);
        let wieder = camt(&format!(
            "{}{}{}",
            bal("OPBD", "1000.00"),
            bal("CLBD", "1250.00"),
            sammler("Rechnung A, Text der Bank geändert")
        ));
        let zweit = einordnen(Betrag::new(100000, 2), d("2027-02-01"), &halten(&a), &wieder).unwrap();
        assert_eq!(zweit, Einordnung::default(), "known at the entry reference");
    }

    // ---------- ADR 0060: dedup hardening ----------

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn eur(s: &str) -> Betrag {
        s.parse().unwrap()
    }

    /// A line of a counterparty with an invented IBAN (check digits 00).
    fn zeile(tag: &str, betrag: &str, text: &str, bankreferenz: Option<&str>) -> Line {
        Line {
            buchungstag: d(tag),
            betrag: eur(betrag),
            name: Some("Muster Vermietung GmbH".into()),
            iban: Some(format!("DE00{:018}", 7)),
            verwendungszweck: text.into(),
            bankreferenz: bankreferenz.map(String::from),
            ..Default::default()
        }
    }

    /// A statement with balances from `anfang` (dated the day before the first line) to the sum.
    fn auszug(anfang: &str, zeilen: Vec<Line>, abgerufen: bool) -> Auszug {
        let von = zeilen.iter().map(|z| z.buchungstag).min().unwrap();
        let bis = zeilen.iter().map(|z| z.buchungstag).max().unwrap();
        let ende = eur(anfang) + zeilen.iter().map(|z| z.betrag).sum::<Betrag>();
        Auszug {
            format: "api",
            iban: None,
            konto: None,
            nummer: None,
            salden: Some(bankformat::Salden {
                anfang: Saldo {
                    betrag: eur(anfang),
                    datum: von.pred_opt().unwrap(),
                },
                ende: Saldo {
                    betrag: ende,
                    datum: bis,
                },
            }),
            anfangsdatum_fehlt: false,
            zeilen,
            waehrung: None,
            abgerufen,
        }
    }

    /// ADR 0060, "Normalised reference text": the same payment with its reference text wrapped
    /// ("; " or a newline, as one source joins wrapped lines) and unwrapped, in other case and with
    /// other spaces, has one identity; the second read adds nothing.
    #[test]
    fn wrapped_and_unwrapped_text_of_one_payment_are_one_line() {
        let datei = auszug(
            "1000.00",
            vec![zeile(
                "2027-03-01",
                "-850.00",
                "Miete Maerz; Objekt 12\nWohnung 3",
                None,
            )],
            false,
        );
        let abruf = auszug(
            "1000.00",
            vec![zeile(
                "2027-03-01",
                "-850.00",
                "  MIETE  Maerz Objekt 12 wohnung 3 ",
                None,
            )],
            true,
        );
        assert_eq!(line_ids(&datei.zeilen), line_ids(&abruf.zeilen));
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &halten(&datei), &abruf).unwrap();
        assert_eq!(e, Einordnung::default());
    }

    /// ADR 0060, "Fetched lines are resolved silently", first with first: two equal payments on
    /// one day read from a file stay two when a fetch reads them with another reference text and
    /// without bank reference (both paired, counted); a third equal one in the fetch is new.
    #[test]
    fn two_equal_payments_from_a_file_and_a_fetch_pair_by_rank() {
        let z = |text: &str| zeile("2027-03-01", "-40.00", text, None);
        let datei = auszug("1000.00", vec![z("Parkhaus 03/27"), z("Parkhaus 03/27")], false);
        let gehalten = halten(&datei);
        let zwei_ = auszug("1000.00", vec![z("PARKHAUS"), z("PARKHAUS")], true);
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &gehalten, &zwei_).unwrap();
        assert_eq!((e.neu.len(), e.gepaart), (0, 2), "{e:?}");
        let drei = auszug("1000.00", vec![z("PARKHAUS"), z("PARKHAUS"), z("PARKHAUS")], true);
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &gehalten, &drei).unwrap();
        assert_eq!((e.neu, e.gepaart), (vec![2], 2));
    }

    /// ADR 0060, "Overlap": a renewal reads from 7 days before the last delivered day; the lines
    /// of the overlap are known and counted, only the days after it are new.
    #[test]
    fn a_renewal_re_reading_the_overlap_adds_only_the_new_days() {
        let tage: Vec<Line> = (1..=10)
            .map(|t| {
                zeile(
                    &format!("2027-03-{t:02}"),
                    "-10.00",
                    &format!("Gebuehr {t}"),
                    Some(&format!("E{t}")),
                )
            })
            .collect();
        let erst = auszug("1000.00", tage.clone(), true);
        let mut neu_ = tage[2..].to_vec();
        neu_.extend((11..=12).map(|t| {
            zeile(
                &format!("2027-03-{t:02}"),
                "-10.00",
                &format!("Gebuehr {t}"),
                Some(&format!("E{t}")),
            )
        }));
        let erneuert = auszug("980.00", neu_, true);
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &halten(&erst), &erneuert).unwrap();
        assert_eq!(e.neu, [8, 9], "{e:?}");
    }

    // ---------- ADR 0060, amended 2026-12-04: a file line and a fetched line of one payment ----------
    //
    // Source of every case below: GoBD Rz. 36 (Geschäftsvorfälle "vollzählig und lückenlos"
    // aufzuzeichnen) and Rz. 40 (completeness by technical controls), § 146 Abs. 1 Satz 1 AO, § 239
    // Abs. 2 HGB (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Belege ohne Buchung am
    // Jahresende", Grundlage): one payment is recorded once, none is lost; and kb
    // banking/kontoauszugsformate-camt-und-mt940.md, "CSV-Profile": a line no rule tells apart from a
    // held one is presented to the person and neither booked nor counted until decided. The pairing
    // rule itself is a rule of the product (ADR 0060).

    /// A line as a bank's CSV export gives it: no bank reference, no IBAN, the name cut short.
    fn csv(tag: &str, betrag: &str, text: &str) -> Line {
        Line {
            name: Some("Muster Vermietung Gmb".into()),
            iban: None,
            ..zeile(tag, betrag, text, None)
        }
    }

    /// The same payment fetched live: the provider's entry reference, IBAN and full name, the text
    /// with its SEPA prefix.
    fn abgerufen(tag: &str, betrag: &str, text: &str, referenz: &str) -> Line {
        zeile(tag, betrag, &format!("SVWZ+{text}"), Some(referenz))
    }

    /// A fee without any counterparty; the fetch (with a reference) words it longer.
    fn gebuehr(tag: &str, referenz: Option<&str>) -> Line {
        Line {
            buchungstag: d(tag),
            betrag: eur("-9.90"),
            verwendungszweck: if referenz.is_some() {
                "Entgelt Kontofuehrung"
            } else {
                "Kontofuehrung"
            }
            .into(),
            bankreferenz: referenz.map(String::from),
            ..Default::default()
        }
    }

    fn datei(anfang: &str, zeilen: Vec<Line>) -> Auszug {
        Auszug {
            format: "csv",
            ..auszug(anfang, zeilen, false)
        }
    }

    fn ohne_salden(mut a: Auszug) -> Auszug {
        a.salden = None;
        a
    }

    /// Exactly one match per line: rent (name cut short in the file), a fee without counterparty
    /// and a credit; the fetch of the same bookings adds no line and opens nothing.
    #[test]
    fn a_fetch_knows_every_line_a_csv_file_holds_once() {
        let mut gutschrift = csv("2027-03-03", "1200.00", "Rechnung 17");
        gutschrift.name = None;
        let held = halten(&datei(
            "1000.00",
            vec![
                csv("2027-03-01", "-850.00", "Miete Maerz"),
                gebuehr("2027-03-02", None),
                gutschrift,
            ],
        ));
        let abruf = auszug(
            "1000.00",
            vec![
                abgerufen("2027-03-01", "-850.00", "Miete Maerz", "E1"),
                gebuehr("2027-03-02", Some("E2")),
                abgerufen("2027-03-03", "1200.00", "Rechnung 17", "E3"),
            ],
            true,
        );
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &held, &abruf).unwrap();
        assert_eq!((e.neu.len(), e.vorgelegt.len(), e.gepaart), (0, 0, 3), "{e:?}");
    }

    /// Two equal payments on one day in the file, the fetch brings both: both known (first with
    /// first); it brings three: one is new.
    #[test]
    fn two_equal_csv_payments_pair_by_rank_and_a_third_is_new() {
        let held = halten(&datei(
            "1000.00",
            vec![
                csv("2027-03-01", "-40.00", "Parkhaus 03/27"),
                csv("2027-03-01", "-40.00", "Parkhaus 03/27"),
            ],
        ));
        let p = |r: &str| abgerufen("2027-03-01", "-40.00", "PARKHAUS 03/27", r);
        let e = einordnen(
            eur("1000.00"),
            d("2027-02-01"),
            &held,
            &auszug("1000.00", vec![p("E1"), p("E2")], true),
        )
        .unwrap();
        assert_eq!((e.neu.len(), e.vorgelegt.len(), e.gepaart), (0, 0, 2), "{e:?}");
        let e = einordnen(
            eur("1000.00"),
            d("2027-02-01"),
            &held,
            &auszug("1000.00", vec![p("E1"), p("E2"), p("E3")], true),
        )
        .unwrap();
        assert_eq!((e.neu.clone(), e.vorgelegt.clone(), e.gepaart), (vec![2], vec![], 2));
    }

    /// Another amount on the same day is another payment: new, and no hint.
    #[test]
    fn a_fetched_line_with_another_amount_is_new() {
        let held = halten(&datei("1000.00", vec![csv("2027-03-01", "-850.00", "Miete Maerz")]));
        let abruf = auszug(
            "1000.00",
            vec![
                abgerufen("2027-03-01", "-850.00", "Miete Maerz", "E1"),
                abgerufen("2027-03-01", "-860.00", "Miete Maerz Garage", "E2"),
            ],
            true,
        );
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &held, &abruf).unwrap();
        assert_eq!((e.neu.clone(), e.vorgelegt.clone(), e.gepaart), (vec![1], vec![], 1));
    }

    /// Same day and amount, but a text the file line does not share: nothing decides it, so the
    /// line is held back for the person (with the held line as hint), never merged and never
    /// stored twice silently; with balances that close without it, and without balances.
    #[test]
    fn a_different_text_is_held_back_for_the_person() {
        let held = halten(&datei("1000.00", vec![csv("2027-03-01", "-850.00", "Miete Maerz")]));
        let abruf = auszug(
            "1000.00",
            vec![abgerufen("2027-03-01", "-850.00", "Dauerauftrag 4711", "E1")],
            true,
        );
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &held, &abruf).unwrap();
        assert_eq!((e.neu.len(), e.vorgelegt.clone(), e.gepaart), (0, vec![0], 0), "{e:?}");
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &held, &ohne_salden(abruf)).unwrap();
        assert_eq!((e.neu.len(), e.vorgelegt.clone(), e.gepaart), (0, vec![0], 0), "{e:?}");
    }

    /// The provider dates a line by its value date when the bank gives no booking date, a day or
    /// two off the file's booking day: inside the days both sources cover, with the same text and
    /// counterparty and exactly one such line on either side it is the held line; with two held
    /// candidates it is held back; three days apart it is another payment.
    #[test]
    fn a_shifted_day_pairs_only_one_to_one() {
        let held = halten(&datei(
            "1000.00",
            vec![
                gebuehr("2027-03-01", None),
                csv("2027-03-02", "-850.00", "Miete Maerz"),
                csv("2027-03-04", "-60.00", "Strom Maerz"),
            ],
        ));
        let abruf = ohne_salden(auszug(
            "1000.00",
            vec![
                gebuehr("2027-03-01", Some("E0")),
                abgerufen("2027-03-03", "-850.00", "Miete Maerz", "E1"),
                abgerufen("2027-03-04", "-60.00", "Strom Maerz", "E2"),
            ],
            true,
        ));
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &held, &abruf).unwrap();
        assert_eq!((e.neu.len(), e.vorgelegt.len(), e.gepaart), (0, 0, 3), "{e:?}");
        let zwei_ = halten(&datei(
            "1000.00",
            vec![
                csv("2027-03-01", "-850.00", "Miete Maerz"),
                csv("2027-03-05", "-850.00", "Miete Maerz"),
            ],
        ));
        let breit = ohne_salden(auszug(
            "1000.00",
            vec![
                abgerufen("2027-03-01", "-1.00", "Porto", "E7"),
                abgerufen("2027-03-03", "-850.00", "Miete Maerz", "E1"),
                abgerufen("2027-03-05", "-2.00", "Porto", "E8"),
            ],
            true,
        ));
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &zwei_, &breit).unwrap();
        assert_eq!(
            (e.neu.clone(), e.vorgelegt.clone(), e.gepaart),
            (vec![0, 2], vec![1], 0),
            "{e:?}"
        );
        let fern = ohne_salden(auszug(
            "1000.00",
            vec![abgerufen("2027-03-05", "-850.00", "Miete Maerz", "E1")],
            true,
        ));
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &held, &fern).unwrap();
        assert_eq!(
            (e.neu.clone(), e.gepaart),
            (vec![0], 0),
            "three days apart is another payment"
        );
    }

    /// Review rev-dedup H2: the file ends on the 10th, the fetch starts on the 11th. A recurring
    /// payment of the 11th equal to the file's line of the 10th is no shifted copy of it (the
    /// periods only touch): never paired. Without balances it waits for the person with the hint,
    /// with balances that close only with it it is new; it is neither lost nor a Konflikt.
    #[test]
    fn rev_shifted_day_without_overlap_is_never_paired() {
        let held = halten(&datei(
            "1000.00",
            vec![
                csv("2027-03-01", "-850.00", "Miete Maerz"),
                csv("2027-03-10", "-9.99", "Abo Cloud"),
            ],
        ));
        let folgt = || {
            vec![
                abgerufen("2027-03-11", "-9.99", "Abo Cloud", "E1"),
                abgerufen("2027-03-12", "-1.00", "Porto", "E2"),
            ]
        };
        let e = einordnen(
            eur("1000.00"),
            d("2027-02-01"),
            &held,
            &ohne_salden(auszug("140.01", folgt(), true)),
        )
        .unwrap();
        assert_eq!(
            (e.neu.clone(), e.vorgelegt.clone(), e.gepaart),
            (vec![1], vec![0], 0),
            "{e:?}"
        );
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &held, &auszug("140.01", folgt(), true)).unwrap();
        assert_eq!(
            (e.neu.clone(), e.vorgelegt.clone(), e.gepaart),
            (vec![0, 1], vec![], 0),
            "{e:?}"
        );
    }

    /// Review rev-dedup L1: of two fetched lines that both contain the file's text, the one with
    /// the same letters and digits is the file's line, not the first by rank; a text of fewer than
    /// four letters and digits is no part of another.
    #[test]
    fn rev_containment_pairs_the_equal_line_first() {
        let held = halten(&datei("1000.00", vec![csv("2027-03-01", "-850.00", "Miete")]));
        let abruf = auszug(
            "1000.00",
            vec![
                zeile("2027-03-01", "-850.00", "Miete Dezember", Some("E1")),
                zeile("2027-03-01", "-850.00", "Miete.", Some("E2")),
            ],
            true,
        );
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &held, &abruf).unwrap();
        assert_eq!(
            (e.neu.clone(), e.vorgelegt.clone(), e.gepaart),
            (vec![0], vec![], 1),
            "{e:?}"
        );
        assert!(gleich_gelesen("Miete", "SVWZ+Miete Maerz") && !gleich_gelesen("17", "Rechnung 17"));
    }

    /// Symmetry: the fetch came first, the file of the same bookings follows; its lines are known.
    #[test]
    fn a_csv_file_after_a_fetch_knows_its_lines() {
        let held = halten(&auszug(
            "1000.00",
            vec![
                abgerufen("2027-03-01", "-850.00", "Miete Maerz", "E1"),
                gebuehr("2027-03-02", Some("E2")),
            ],
            true,
        ));
        let file = datei(
            "1000.00",
            vec![csv("2027-03-01", "-850.00", "Miete Maerz"), gebuehr("2027-03-02", None)],
        );
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &held, &file).unwrap();
        assert_eq!((e.neu.len(), e.vorgelegt.len(), e.gepaart), (0, 0, 2), "{e:?}");
    }

    /// ADR 0060 with ADR 0027: a known bank reference with another amount is not the held line; the
    /// statement does not continue the lines held and is refused as a Konflikt, nothing merged.
    #[test]
    fn a_changed_amount_for_a_known_bank_reference_stays_a_konflikt() {
        let erst = auszug(
            "1000.00",
            vec![zeile("2027-03-01", "-850.00", "Miete Maerz", Some("E1"))],
            true,
        );
        let wieder = auszug(
            "1000.00",
            vec![zeile("2027-03-01", "-860.00", "Miete Maerz", Some("E1"))],
            true,
        );
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &halten(&erst), &wieder).unwrap_err();
        assert_eq!(e.code, Code::Conflict, "{}", e.message);
    }

    /// A card payment as a bank's CSV export gives it (merchant, city and country as name and as
    /// text) and as the provider fetches it (the merchant as name, no text, an entry reference):
    /// one payment, paired without balances. Another merchant without text on that day and amount
    /// is held back (ADR 0060: an empty text is read as the counterparty's name).
    #[test]
    fn a_fetched_card_payment_without_text_pairs_by_its_name() {
        let karte = |tag: &str, betrag: &str| Line {
            name: Some("hostinger.com, Larnaka, CY".into()),
            iban: None,
            ..zeile(tag, betrag, "hostinger.com, Larnaka, CY", None)
        };
        let abruf = |tag: &str, betrag: &str, name: &str, r: &str| Line {
            name: Some(name.into()),
            iban: None,
            ..zeile(tag, betrag, "", Some(r))
        };
        let held = halten(&ohne_salden(datei(
            "1000.00",
            vec![karte("2027-03-01", "-42.93"), karte("2027-03-02", "-42.60")],
        )));
        let a = ohne_salden(auszug(
            "1000.00",
            vec![
                abruf("2027-03-01", "-42.93", "hostinger.com", "E1"),
                abruf("2027-03-02", "-42.60", "netflix.com", "E2"),
            ],
            true,
        ));
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &held, &a).unwrap();
        assert_eq!((e.neu.len(), e.vorgelegt.clone(), e.gepaart), (0, vec![1], 1), "{e:?}");
    }

    /// ADR 0060 with ADR 0058 (review of #38): the same payment held from a CSV file (no bank
    /// reference, counterparty by name only, the portal's text) and fetched live (a bank reference,
    /// IBAN, the API's text) without balances is paired, not stored a second time.
    #[test]
    fn a_fetched_line_with_a_reference_pairs_a_csv_line_without_balances() {
        let mut csv = zeile("2027-03-01", "-850.00", "Miete Maerz Objekt 12", None);
        csv.iban = None;
        let mut datei = auszug("1000.00", vec![csv], false);
        datei.salden = None;
        let gehalten = halten(&datei);
        let mut abruf = auszug(
            "1000.00",
            vec![zeile(
                "2027-03-01",
                "-850.00",
                "SVWZ+Miete Maerz Objekt 12 EREF+X1",
                Some("E-77"),
            )],
            true,
        );
        abruf.salden = None;
        let e = einordnen(eur("1000.00"), d("2027-02-01"), &gehalten, &abruf).unwrap();
        assert_eq!((e.neu.len(), e.gepaart), (0, 1), "the payment is stored twice: {e:?}");
    }
}
