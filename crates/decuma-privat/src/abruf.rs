//! The Belegabruf (#54): the Belege the tax administration holds for a Person (Lohnsteuerbescheinigung
//! and others), fetched with her own ELSTER certificate, listed by Anlage and Zeile after the
//! published rules of the tax administration (rule data `einkommensteuer vast_lstb`), and adopted
//! value by value. A fetched value is no Angabe until the Person adopts it: adopted eDaten count as
//! her own Angaben (§ 150 Abs. 7 Satz 2 AO), so nothing is adopted without her.
//! kb einkommensteuer/belegabruf-vorausgefuellte-steuererklaerung.md.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, Utc};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use decuma_ports::eric::{attributes, blocks, texts};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::befehle::{AngabePayload, Uebernommen, angabe_schreiben};
use crate::{erklaerung_da, internal, laden, natuerlich, tx, validation};

const FLAG: &str = "eric";
const LSTB: &str = "lohnsteuerbescheinigung";

/// One rule of the rule data `einkommensteuer vast_lstb` (see the file for the fields).
#[derive(Clone, Debug, Deserialize)]
pub struct Regel {
    pub schluessel: String,
    pub belegart: String,
    pub felder: Vec<String>,
    pub nummer: String,
    #[serde(default)]
    pub klassen: Vec<String>,
    pub anlage: String,
    pub zeile: i64,
    #[serde(default)]
    pub angabe: Option<String>,
}

/// A value of a fetched Beleg where the Erklärung takes it.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "PrefillValue")]
pub struct Wert {
    /// The Kennung of the field of the Erklärung (E0200204, ...).
    pub field: String,
    /// The number on the paper Lohnsteuerbescheinigung, where it has one.
    pub number: String,
    /// N, Vorsorgeaufwand.
    pub form: String,
    pub line: i64,
    /// The field of the Angabe it is adopted into; none: shown only.
    pub input_field: Option<String>,
    /// An amount with cents, or the Steuerklasse (I to VI).
    pub value: String,
}

/// A decoded Beleg, read.
#[derive(Debug, PartialEq)]
pub struct Beleg {
    pub belegart: String,
    pub schemaversion: String,
    pub aussteller: Option<String>,
    pub idnr: Option<String>,
    pub werte: Vec<Wert>,
}

const ROEMISCH: [&str; 7] = ["", "I", "II", "III", "IV", "V", "VI"];

/// Reads a decoded Beleg and places its values after `regeln`. None: no VaSt Beleg.
pub fn lesen(xml: &str, regeln: &[Regel]) -> Option<Beleg> {
    let belegart = first_vast(xml)?;
    let body = blocks(xml, &belegart).into_iter().next()?;
    let one = |b: &str, n: &str| texts(b, n).into_iter().next().filter(|t| !t.is_empty());
    let klasse = blocks(body, "ELStAM").first().and_then(|b| one(b, "Klasse"));
    let grund = blocks(body, "Besteuerungsgrund").into_iter().next().unwrap_or_default();
    let werte = regeln
        .iter()
        .filter(|r| r.belegart == belegart)
        .filter(|r| r.klassen.is_empty() || klasse.as_ref().is_some_and(|k| r.klassen.contains(k)))
        .filter_map(|r| {
            let value = if r.felder == ["Klasse"] {
                let k: usize = klasse.as_ref()?.parse().ok()?;
                ROEMISCH.get(k).filter(|s| !s.is_empty())?.to_string()
            } else {
                let teile: Vec<Decimal> = r.felder.iter().filter_map(|f| one(grund, f)?.parse().ok()).collect();
                if teile.is_empty() {
                    return None;
                }
                teile.iter().sum::<Decimal>().to_string()
            };
            Some(Wert {
                field: r.schluessel.clone(),
                number: r.nummer.clone(),
                form: r.anlage.clone(),
                line: r.zeile,
                input_field: r.angabe.clone(),
                value,
            })
        })
        .collect();
    Some(Beleg {
        schemaversion: attributes(xml, &belegart, "version")
            .into_iter()
            .next()
            .unwrap_or_default(),
        aussteller: one(body, "ArbGName"),
        idnr: blocks(body, "Allgemein").first().and_then(|b| one(b, "IdNr")),
        belegart,
        werte,
    })
}

/// The local name of the first element named VaSt_...
fn first_vast(xml: &str) -> Option<String> {
    xml.split('<').skip(1).find_map(|t| {
        let name = t.split([' ', '>', '/', '\n', '\r', '\t']).next()?;
        let local = name.rsplit(':').next()?;
        local.starts_with("VaSt_").then(|| local.to_string())
    })
}

/// The values of a Beleg per field of the Angabe: amounts added (Nr. 17 and 18), the Steuerklasse
/// as it is.
pub fn je_angabe(werte: &[Wert], nur: Option<&[String]>) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for w in werte.iter().filter(|w| nur.is_none_or(|n| n.contains(&w.field))) {
        let Some(f) = &w.input_field else { continue };
        let neu = match (
            out.get(f).and_then(|x| x.parse::<Decimal>().ok()),
            w.value.parse::<Decimal>(),
        ) {
            (Some(a), Ok(b)) => (a + b).to_string(),
            _ => w.value.clone(),
        };
        out.insert(f.clone(), neu);
    }
    out
}

fn gleich(a: &str, b: &Value) -> bool {
    match (a.parse::<Decimal>(), b) {
        (Ok(x), Value::String(s)) => s.parse::<Decimal>().is_ok_and(|y| x == y),
        (Ok(x), Value::Number(n)) => n.to_string().parse::<Decimal>().is_ok_and(|y| x == y),
        (_, Value::String(s)) => s == a,
        _ => false,
    }
}

// ---------- the records ----------

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    jahr: i32,
    person_id: Uuid,
    belegart: String,
    aussteller: Option<String>,
    werte: sqlx::types::Json<Vec<Wert>>,
    abgerufen_am: DateTime<Utc>,
    angabe_id: Option<Uuid>,
}

async fn rows(ctx: &mut Ctx, jahr: i32) -> Result<Vec<Row>, Error> {
    Ok(sqlx::query_as(
        "select id, jahr, person_id, belegart, aussteller, werte, abgerufen_am, angabe_id from est_abruf
          where jahr = $1 order by person_id, belegart, abgerufen_am, id",
    )
    .bind(jahr)
    .fetch_all(ctx.db())
    .await?)
}

/// The Angabe a fetched Lohnsteuerbescheinigung goes into: the one it was adopted into, else the
/// Person's only Lohnsteuerbescheinigung no other fetched Beleg was adopted into; none: a new one.
async fn ziel(ctx: &mut Ctx, r: &Row) -> Result<Option<(Uuid, Value, Vec<Uuid>)>, Error> {
    let alle: Vec<(Uuid, Value, Vec<Uuid>)> = sqlx::query_as(
        "select id, werte, beleg_ids from est_angabe where jahr = $1 and art = 'lohnsteuerbescheinigung' and bezug = $2",
    )
    .bind(r.jahr)
    .bind(r.person_id)
    .fetch_all(ctx.db())
    .await?;
    if let Some(id) = r.angabe_id {
        return Ok(alle.into_iter().find(|a| a.0 == id));
    }
    let belegt: Vec<Uuid> =
        sqlx::query_scalar("select angabe_id from est_abruf where jahr = $1 and angabe_id is not null and id <> $2")
            .bind(r.jahr)
            .bind(r.id)
            .fetch_all(ctx.db())
            .await?;
    let frei: Vec<_> = alle.into_iter().filter(|a| !belegt.contains(&a.0)).collect();
    Ok(match <[_; 1]>::try_from(frei) {
        Ok([a]) => Some(a),
        Err(_) => None,
    })
}

// ---------- prefill.fetch ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "PrefillFetchPayload")]
pub struct FetchPayload {
    pub year: i32,
    /// The Person whose data are fetched, with her own certificate and IdNr.
    pub person: Uuid,
}

pub struct Fetch;

impl Command for Fetch {
    const NAME: &'static str = "prefill.fetch";
    const DESCRIPTION: &'static str = "Fetches the data the tax administration holds for the Person (Lohnsteuerbescheinigung and other Belege) with the stored ELSTER certificate. Nothing becomes an Angabe: the values are listed with Anlage and Zeile (prefill.list) until the Person adopts them (prefill.adopt). A person only.";
    const FLAG: Option<&'static str> = Some(FLAG);
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = FetchPayload;
    type Output = PrefillList;
    async fn handle(p: FetchPayload, ctx: &mut Ctx) -> Result<PrefillList, Error> {
        natuerlich(ctx).await?;
        erklaerung_da(ctx, p.year).await?;
        let g = laden(ctx, p.year).await?;
        let Some(person) = g.personen.iter().find(|x| x.id == p.person) else {
            return Err(validation(
                "person: no Person of this Erklärung",
                "person: keine Person dieser Erklärung",
            ));
        };
        let (name, spalte): (String, Option<String>) =
            sqlx::query_as("select vorname || ' ' || nachname, idnr from person where id = $1")
                .bind(p.person)
                .fetch_one(ctx.db())
                .await?;
        let Some(idnr) = person.stamm.identifikationsnummer.clone().or(spalte) else {
            return Err(
                Error::new(Code::Conflict, "the Person has no IdNr; the data are fetched by it")
                    .de("Für die Person ist keine IdNr eingetragen; der Abruf geht über sie.")
                    .next("Enter the IdNr of the Person.")
                    .next_de("IdNr der Person eintragen"),
            );
        };
        if idnr.len() != 11 || !idnr.bytes().all(|b| b.is_ascii_digit()) {
            return Err(
                Error::new(Code::Conflict, "the IdNr of the Person is not eleven digits")
                    .de("Die IdNr der Person hat nicht elf Ziffern.")
                    .next("Correct the IdNr of the Person.")
                    .next_de("IdNr der Person berichtigen"),
            );
        }
        let tag = NaiveDate::from_ymd_opt(p.year, 12, 31).ok_or_else(|| internal("year"))?;
        let regeln: Vec<Regel> = match decuma_regelwerk::gueltig_lesen(ctx, "einkommensteuer", "vast_lstb", tag).await?
        {
            Some(r) => serde_json::from_value(r.inhalt).map_err(internal)?,
            None => {
                return Err(
                    Error::new(Code::Conflict, format!("the fetch for {} is not built yet", p.year))
                        .de(format!("Der Abruf für {} ist noch nicht eingebaut.", p.year))
                        .next("Enter the values of the Lohnsteuerbescheinigung in the interview.")
                        .next_de("Werte der Lohnsteuerbescheinigung im Interview eintragen"),
                );
            }
        };
        let documents = decuma_meldung::eric::fetch_vast(ctx, &idnr, p.year, &name).await?;
        // A new fetch replaces what was fetched and not adopted.
        sqlx::query("delete from est_abruf where jahr = $1 and person_id = $2 and angabe_id is null")
            .bind(p.year)
            .bind(p.person)
            .execute(ctx.db())
            .await?;
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        for d in documents {
            let Some(b) = lesen(&d, &regeln) else { continue };
            // Master data of the Person, and a Beleg of another IdNr, are not hers to adopt.
            if b.belegart.starts_with("VaSt_Pers") || b.idnr.as_ref().is_some_and(|i| *i != idnr) {
                continue;
            }
            // The Beleg as delivered: the same content is the same Beleg.
            let beleg = hex::encode(&<sha2::Sha256 as sha2::Digest>::digest(d.as_bytes())[..16]);
            sqlx::query(
                "insert into est_abruf (mandant_id, id, jahr, person_id, belegart, beleg, schemaversion, aussteller, werte, abgerufen_am, actor)
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
                 on conflict (mandant_id, jahr, person_id, beleg) do update set abgerufen_am = excluded.abgerufen_am",
            )
            .bind(ctx.target.id())
            .bind(Uuid::new_v4())
            .bind(p.year)
            .bind(p.person)
            .bind(&b.belegart)
            .bind(beleg)
            .bind(&b.schemaversion)
            .bind(&b.aussteller)
            .bind(json!(b.werte))
            .bind(ctx.now)
            .bind(&actor)
            .execute(ctx.db())
            .await?;
        }
        liste(ctx, p.year).await
    }
}

// ---------- prefill.list ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct PrefillValueOut {
    #[serde(flatten)]
    pub wert: Wert,
    /// The value of the Angabe it goes into, where that differs.
    pub entered: Option<String>,
    /// Adopted: the Angabe holds this value.
    pub adopted: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PrefillDocument {
    pub id: Uuid,
    pub person: Uuid,
    /// VaSt_LStB (Lohnsteuerbescheinigung), VaSt_RBM, ...
    pub kind: String,
    pub label: String,
    /// The issuer (employer) as the Beleg names it.
    pub issuer: Option<String>,
    pub fetched_at: DateTime<Utc>,
    /// The Angabe it was adopted into.
    pub input_id: Option<Uuid>,
    pub values: Vec<PrefillValueOut>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PrefillList {
    pub documents: Vec<PrefillDocument>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "PrefillYearPayload")]
pub struct YearPayload {
    pub year: i32,
}

pub struct List;

impl Command for List {
    const NAME: &'static str = "prefill.list";
    const DESCRIPTION: &'static str = "The values fetched from the tax administration for the year: per Beleg its values with Anlage, Zeile and the field they go into, the entered value where it differs, and whether it is adopted.";
    const KIND: Kind = Kind::Query;
    const FLAG: Option<&'static str> = Some(FLAG);
    type Payload = YearPayload;
    type Output = PrefillList;
    async fn handle(p: YearPayload, ctx: &mut Ctx) -> Result<PrefillList, Error> {
        natuerlich(ctx).await?;
        liste(ctx, p.year).await
    }
}

pub(crate) async fn liste(ctx: &mut Ctx, jahr: i32) -> Result<PrefillList, Error> {
    let sp = ctx.sprache;
    let mut documents = vec![];
    for r in rows(ctx, jahr).await? {
        let werte = match ziel(ctx, &r).await? {
            Some((_, w, _)) if r.belegart == "VaSt_LStB" => w,
            _ => Value::Null,
        };
        let summe = je_angabe(&r.werte.0, None);
        let values = r
            .werte
            .0
            .iter()
            .map(|w| {
                let da = w.input_field.as_ref().map(|f| (&werte[f], summe.get(f)));
                let (entered, adopted) = match da {
                    Some((Value::Null, _)) | None => (None, false),
                    Some((e, Some(s))) if gleich(s, e) => (None, r.angabe_id.is_some()),
                    Some((e, _)) => (
                        Some(e.as_str().map(String::from).unwrap_or_else(|| e.to_string())),
                        false,
                    ),
                };
                PrefillValueOut {
                    wert: w.clone(),
                    entered,
                    adopted,
                }
            })
            .collect();
        let label = match r.belegart.as_str() {
            "VaSt_LStB" => tx(sp, "Lohnsteuerbescheinigung", "Lohnsteuerbescheinigung"),
            other => other.trim_start_matches("VaSt_").to_string(),
        };
        documents.push(PrefillDocument {
            id: r.id,
            person: r.person_id,
            kind: r.belegart,
            label,
            issuer: r.aussteller,
            fetched_at: r.abgerufen_am,
            input_id: r.angabe_id,
            values,
        });
    }
    Ok(PrefillList { documents })
}

// ---------- prefill.adopt ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "PrefillAdoptPayload")]
pub struct AdoptPayload {
    /// The fetched Beleg (prefill.list, documents[].id).
    pub id: Uuid,
    /// The Kennungen to adopt (values[].field); absent: every value that has a field to go into.
    #[serde(default)]
    pub fields: Option<Vec<String>>,
}

pub struct Adopt;

impl Command for Adopt {
    const NAME: &'static str = "prefill.adopt";
    const DESCRIPTION: &'static str = "Adopts values of a fetched Beleg into the Person's Angabe (one, some or all): they then count as her own Angaben (§ 150 Abs. 7 Satz 2 AO). A value that differs from an entered one replaces it.";
    const FLAG: Option<&'static str> = Some(FLAG);
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AdoptPayload;
    type Output = Uebernommen;
    async fn handle(p: AdoptPayload, ctx: &mut Ctx) -> Result<Uebernommen, Error> {
        natuerlich(ctx).await?;
        let r: Option<Row> = sqlx::query_as(
            "select id, jahr, person_id, belegart, aussteller, werte, abgerufen_am, angabe_id from est_abruf where id = $1",
        )
        .bind(p.id)
        .fetch_optional(ctx.db())
        .await?;
        let Some(r) = r else {
            return Err(
                Error::new(Code::NotFound, "no such fetched Beleg").de("Diesen abgerufenen Beleg gibt es nicht.")
            );
        };
        let neu = je_angabe(&r.werte.0, p.fields.as_deref());
        if r.belegart != "VaSt_LStB" || neu.is_empty() {
            return Err(validation(
                "fields: nothing of this Beleg goes into an Angabe yet",
                "fields: Von diesem Beleg geht noch nichts in eine Angabe.",
            ));
        }
        let (id, mut werte, beleg_ids) = match ziel(ctx, &r).await? {
            Some((id, w, b)) => (Some(id), w, b),
            None => (None, json!({}), vec![]),
        };
        for (f, v) in neu {
            werte[f] = json!(v);
        }
        let a = AngabePayload {
            jahr: r.jahr,
            id,
            art: LSTB.into(),
            bezug: Some(r.person_id),
            werte,
            herkunft: None,
            beleg_ids,
        };
        let angabe_id = angabe_schreiben(ctx, &a, "elster").await?;
        sqlx::query("update est_abruf set angabe_id = $2 where id = $1")
            .bind(r.id)
            .bind(angabe_id)
            .execute(ctx.db())
            .await?;
        Ok(Uebernommen { angabe_id })
    }
}
