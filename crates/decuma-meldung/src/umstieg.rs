//! Migration 1 (#126): switching from another program. The journal comes in as DATEV-Format files
//! (`decuma_buchhaltung::datev`), is analysed without posting (a query with a hash of its state),
//! checked against the Summen- und Saldenliste of the old system and against the Meldungen filed
//! before, and applied in one Command that only a person gives. Take back reverses everything by
//! Storno. Rules: kb accounting/datev-format-export-und-import.md ("Folgen für die Software") and
//! jahresabschluss/jahreswechsel-eroeffnung-und-festschreibung.md ("Einstieg während des
//! Geschäftsjahrs", Weg B and C).
//!
//! Foreign keys and accounts with an automatic function are mapped by the Mandant's answers, which
//! are remembered per Betrieb (`umstieg_zuordnung`); the kb names no rows of a mapping table, so no
//! key is mapped by default and none is guessed.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine;
use chrono::{Datelike, NaiveDate};
use decuma_belege::Ablage;
use decuma_buchhaltung::datev::{self, Zuordnung};
use decuma_buchhaltung::journal::{self, Basis, Neu, Plan, Seite, Zeile};
use decuma_buchhaltung::regeln::Tage;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache, Target};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{Verlauf, conflict, internal, validation};

fn nicht_gefunden() -> Error {
    Error::new(Code::NotFound, "no such Umstieg")
        .de("Diesen Umstieg gibt es nicht.")
        .next("List the Umstiege with migration.list.")
        .next_de("Sieh in der Liste der Umstiege nach.")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "UmstiegArt")]
pub enum Art {
    /// At the start of a Wirtschaftsjahr: opening balances only.
    Jahresbeginn,
    /// During the year: opening balances and every Buchung up to the end of a Voranmeldungszeitraum.
    LaufendesJahr,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DateiEintrag {
    pub name: String,
    pub hash: String,
    #[serde(rename = "delivery_id")]
    pub einlieferung_id: Uuid,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MeldungAntwort {
    /// extern_abgegeben or nicht_abgegeben.
    #[serde(rename = "answer")]
    pub antwort: String,
    #[serde(default)]
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: Option<NaiveDate>,
    #[serde(default)]
    pub transferticket: Option<String>,
    /// Kennzahl to value as transmitted.
    #[serde(default)]
    pub werte: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct KontoAntwort {
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
}

/// One balance of a Summen- und Saldenliste: Soll minus Haben.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "UmstiegSaldo")]
pub struct Saldo {
    pub konto: String,
    pub saldo: Betrag,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    betrieb_id: Uuid,
    art: String,
    beginn: NaiveDate,
    zustand: String,
    dateien: Value,
    salden: Option<Value>,
    eroeffnung: Option<Value>,
    akzeptiert: Value,
    meldungen: Value,
    antworten: Value,
    konten: Value,
    checkliste: Value,
    buchungen: Vec<Uuid>,
    kontakte: Value,
    belege: Value,
    angelegt: Value,
}

async fn laden(ctx: &mut Ctx, id: Uuid) -> Result<Row, Error> {
    sqlx::query_as(
        "select id, betrieb_id, art, beginn, zustand, dateien, salden, eroeffnung, akzeptiert, meldungen,
                antworten, konten, checkliste, buchungen, kontakte, belege, angelegt
         from umstieg where id = $1",
    )
    .bind(id)
    .fetch_optional(ctx.db())
    .await?
    .ok_or_else(nicht_gefunden)
}

fn von<T: serde::de::DeserializeOwned + Default>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_default()
}

async fn offen(ctx: &mut Ctx, id: Uuid) -> Result<Row, Error> {
    let r = laden(ctx, id).await?;
    if r.zustand != "offen" {
        return Err(conflict(
            format!("this Umstieg is {}; it is not changed any more", r.zustand),
            format!(
                "Dieser Umstieg ist {}; er wird nicht mehr geändert.",
                zustand_de(&r.zustand)
            ),
            "Take it back (migration.roll_back) or start a new Umstieg.",
            "Nimm ihn zurück oder beginne einen neuen Umstieg.",
        ));
    }
    Ok(r)
}

fn zustand_de(z: &str) -> &str {
    match z {
        "angewendet" => "angewendet",
        "zurueckgenommen" => "zurückgenommen",
        _ => "offen",
    }
}

async fn setzen(ctx: &mut Ctx, id: Uuid, feld: &str, wert: Value) -> Result<(), Error> {
    let sql = match feld {
        "dateien" => "update umstieg set dateien = $2 where id = $1",
        "salden" => "update umstieg set salden = $2 where id = $1",
        "eroeffnung" => "update umstieg set eroeffnung = $2 where id = $1",
        "akzeptiert" => "update umstieg set akzeptiert = $2 where id = $1",
        "meldungen" => "update umstieg set meldungen = $2 where id = $1",
        "antworten" => "update umstieg set antworten = $2 where id = $1",
        "konten" => "update umstieg set konten = $2 where id = $1",
        "kontakte" => "update umstieg set kontakte = $2 where id = $1",
        "belege" => "update umstieg set belege = $2 where id = $1",
        _ => "update umstieg set checkliste = $2 where id = $1",
    };
    sqlx::query(sql).bind(id).bind(wert).execute(ctx.db()).await?;
    Ok(())
}

/// The Wirtschaftsjahr of the Betrieb is the calendar year (the product keeps no other one).
fn wj_beginn(d: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(d.year(), 1, 1).unwrap_or(d)
}

/// A Voranmeldungszeitraum before the cut of an applied Umstieg is never filed from Decuma: its
/// values would come from imported lines (domain review answer 2). Answered "extern abgegeben" it
/// is recorded; answered "nicht abgegeben" it is handed in from the previous system first.
pub async fn vor_dem_stichtag(ctx: &mut Ctx, bis: NaiveDate) -> Result<(), Error> {
    let vor: bool =
        sqlx::query_scalar("select exists(select 1 from umstieg where zustand = 'angewendet' and beginn > $1)")
            .bind(bis)
            .fetch_one(ctx.db())
            .await?;
    if vor {
        return Err(conflict(
            "this period lies before the switch to Decuma; its Voranmeldung is not filed from Decuma",
            "Dieser Zeitraum liegt vor dem Umstieg auf Decuma; seine Voranmeldung wird nicht aus Decuma abgegeben.",
            "File it from the previous system, then record it as filed elsewhere.",
            "aus dem bisherigen System abgeben, dann als extern abgegeben erfassen",
        ));
    }
    Ok(())
}

// ---------- anlegen ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "UmstiegAnlegenPayload")]
pub struct AnlegenPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "kind")]
    pub art: Art,
    /// The first day Decuma keeps the books: the start of the Wirtschaftsjahr, or the day after
    /// the end of a Voranmeldungszeitraum (the cut).
    #[serde(rename = "start")]
    pub beginn: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "UmstiegAngelegt")]
pub struct Angelegt {
    pub umstieg_id: Uuid,
    /// The last day of the old program's books.
    pub stichtag: NaiveDate,
}

pub struct Anlegen;

impl Command for Anlegen {
    const NAME: &'static str = "migration.create";
    const DESCRIPTION: &'static str = "Start switching from another program: at the start of the Wirtschaftsjahr (opening balances only) or during the year (opening balances and every Buchung up to the end of a Voranmeldungszeitraum). Refused when the Betrieb has Buchungen before that day.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AnlegenPayload;
    type Output = Angelegt;
    async fn handle(p: AnlegenPayload, ctx: &mut Ctx) -> Result<Angelegt, Error> {
        let betrieb = decuma_buchhaltung::betrieb(ctx, p.betrieb_id).await?;
        let erster_tag = |d: NaiveDate| d.day() == 1;
        let gueltig = match p.art {
            Art::Jahresbeginn => p.beginn == wj_beginn(p.beginn),
            Art::LaufendesJahr => erster_tag(p.beginn) && p.beginn != wj_beginn(p.beginn),
        };
        if !gueltig {
            return Err(validation(
                "beginn is the first day of the Wirtschaftsjahr (jahresbeginn) or the first day after a Voranmeldungszeitraum within the year (laufendes_jahr)",
                "Der Beginn ist der erste Tag des Wirtschaftsjahrs (zum Jahresbeginn) oder der erste Tag nach einem Voranmeldungszeitraum im laufenden Jahr.",
            ));
        }
        let laufend: Option<Uuid> =
            sqlx::query_scalar("select id from umstieg where betrieb_id = $1 and zustand <> 'zurueckgenommen'")
                .bind(betrieb)
                .fetch_optional(ctx.db())
                .await?;
        if let Some(id) = laufend {
            return Err(conflict(
                format!("the Betrieb has an Umstieg already ({id})"),
                "Für diesen Betrieb gibt es schon einen Umstieg.",
                "Continue that Umstieg, or take it back first.",
                "Setze diesen Umstieg fort oder nimm ihn zuerst zurück.",
            ));
        }
        let vorher: i64 = sqlx::query_scalar(
            "select count(*) from buchung b where b.betrieb_id = $1 and b.datum < $2 and b.storno_von is null
               and not exists (select 1 from buchung s where s.storno_von = b.id)",
        )
        .bind(betrieb)
        .bind(p.beginn)
        .fetch_one(ctx.db())
        .await?;
        if vorher > 0 {
            return Err(conflict(
                format!("the Betrieb has {vorher} Buchungen before {}", p.beginn),
                format!(
                    "Der Betrieb hat schon {vorher} Buchungen vor dem {}.",
                    ctx.sprache.tag(p.beginn)
                ),
                "Import into a Betrieb without Buchungen before the cut, or reverse them first.",
                "Importiere in einen Betrieb ohne Buchungen vor dem Stichtag oder storniere diese zuerst.",
            ));
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into umstieg (mandant_id, id, betrieb_id, art, beginn, erstellt_am) values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(betrieb)
        .bind(if p.art == Art::Jahresbeginn { "jahresbeginn" } else { "laufendes_jahr" })
        .bind(p.beginn)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Angelegt {
            umstieg_id: id,
            stichtag: p.beginn.pred_opt().unwrap_or(p.beginn),
        })
    }
}

// ---------- Dateien ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "UmstiegDateiPayload")]
pub struct DateiPayload {
    pub umstieg_id: Uuid,
    /// The file name, for the messages.
    pub name: String,
    /// The DATEV-Format file (Buchungsstapel), base64. Not written to the Command-Log.
    #[schemars(extend("contentEncoding" = "base64"))]
    #[serde(rename = "content")]
    pub inhalt: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DateiAufgenommen {
    pub umstieg_id: Uuid,
    pub hash: String,
    #[serde(rename = "rows")]
    pub zeilen: usize,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    /// The same file was added before; nothing changed.
    pub schon_da: bool,
}

pub struct DateiHinzufuegen;

impl Command for DateiHinzufuegen {
    const NAME: &'static str = "migration.add_file";
    const DESCRIPTION: &'static str = "Add a DATEV-Format Buchungsstapel to an Umstieg. The file is stored unchanged with its hash; a file the reader does not understand is refused as a whole (file, line, field). The same file again returns the first result.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const SECRET: &'static [&'static str] = &["content"];
    type Payload = DateiPayload;
    type Output = DateiAufgenommen;
    async fn handle(p: DateiPayload, ctx: &mut Ctx) -> Result<DateiAufgenommen, Error> {
        let r = offen(ctx, p.umstieg_id).await?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(p.inhalt.as_bytes())
            .map_err(|_| validation("inhalt is not base64", "inhalt ist kein base64."))?;
        let st = datev::lesen(&p.name, &bytes)?;
        if st.vorlauf.sachkontenlaenge != 4 {
            return Err(validation(
                format!(
                    "{}: Sachkontenlänge {}; Decuma keeps Sachkonten of four digits",
                    p.name, st.vorlauf.sachkontenlaenge
                ),
                format!(
                    "{}: Sachkontenlänge {}; Decuma führt vierstellige Sachkonten.",
                    p.name, st.vorlauf.sachkontenlaenge
                ),
            )
            .next("Export the books from the previous program with an account length of 4.")
            .next_de("Exportiere die Bücher im bisherigen Programm mit der Sachkontenlänge 4."));
        }
        let b = st.vorlauf.wirtschaftsjahr_beginn;
        if (b.month(), b.day()) != (1, 1) {
            return Err(validation(
                format!("{}: the Wirtschaftsjahr begins on {b}; Decuma takes over books whose Wirtschaftsjahr is the calendar year", p.name),
                format!("{}: Das Wirtschaftsjahr beginnt am {}; Decuma übernimmt Bücher, deren Wirtschaftsjahr das Kalenderjahr ist.", p.name, ctx.sprache.tag(b)),
            )
            .next("Keep these books in the previous program.")
            .next_de("Führe diese Bücher im bisherigen Programm weiter."));
        }
        let hash = hex::encode(Sha256::digest(&bytes));
        let mut dateien: Vec<DateiEintrag> = von(&r.dateien);
        let antwort = |schon_da| DateiAufgenommen {
            umstieg_id: r.id,
            hash: hash.clone(),
            zeilen: st.zeilen.len(),
            von: st.vorlauf.von,
            bis: st.vorlauf.bis,
            schon_da,
        };
        if dateien.iter().any(|d| d.hash == hash) {
            return Ok(antwort(true));
        }
        let einlieferung = ablegen(ctx, r.id, bytes, "text/csv").await?;
        dateien.push(DateiEintrag {
            name: p.name,
            hash: hash.clone(),
            einlieferung_id: einlieferung,
        });
        setzen(ctx, r.id, "dateien", json!(dateien)).await?;
        Ok(antwort(false))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DateiEntfernenPayload {
    pub umstieg_id: Uuid,
    /// The SHA-256 of the file as the analysis shows it.
    pub hash: String,
}

pub struct DateiEntfernen;

impl Command for DateiEntfernen {
    const NAME: &'static str = "migration.remove_file";
    const DESCRIPTION: &'static str = "Take a file (Buchungen or contacts, by its hash) out of an Umstieg that is not applied yet; the stored file itself stays.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = DateiEntfernenPayload;
    type Output = Zugeordnet;
    async fn handle(p: DateiEntfernenPayload, ctx: &mut Ctx) -> Result<Zugeordnet, Error> {
        let r = offen(ctx, p.umstieg_id).await?;
        let mut d: Vec<DateiEintrag> = von(&r.dateien);
        let mut k: Vec<KontakteEintrag> = von(&r.kontakte);
        let (n, m) = (d.len(), k.len());
        d.retain(|x| x.hash != p.hash);
        // A contacts file by its own hash or that of the file it came from (both parts of a
        // DATEV file).
        k.retain(|x| x.hash != p.hash && x.source_hash != p.hash);
        if d.len() == n && k.len() == m {
            return Err(validation(
                "no file of this Umstieg has this hash",
                "Keine Datei dieses Umstiegs hat diesen Hash.",
            ));
        }
        setzen(ctx, r.id, "dateien", json!(d)).await?;
        setzen(ctx, r.id, "kontakte", json!(k)).await?;
        Ok(Zugeordnet { umstieg_id: r.id })
    }
}

/// Stores a file of an Umstieg unchanged in the Belegablage with its Einlieferung (channel
/// datei_import, key `umstieg:<id>:<hash>`): the provenance of every imported file.
async fn ablegen(ctx: &mut Ctx, umstieg: Uuid, bytes: Vec<u8>, medientyp: &str) -> Result<Uuid, Error> {
    let ablage = ctx.services.get::<Ablage>()?;
    let h = ablage.ablegen(ctx, bytes, medientyp).await?;
    let einlieferung = Uuid::new_v4();
    sqlx::query(
        "insert into einlieferung (mandant_id, id, kanal, actor, schluessel, seiten, eingegangen_am)
         values ($1, $2, 'datei_import', $3, $4, $5, $6)",
    )
    .bind(ctx.target.id())
    .bind(einlieferung)
    .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
    .bind(format!("umstieg:{umstieg}:{}", hex::encode(h)))
    .bind(vec![h.to_vec()])
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(einlieferung)
}

fn hash_von(h: &str) -> Result<decuma_belege::Hash, Error> {
    hex::decode(h)
        .ok()
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| internal("stored hash"))
}

fn base64_lesen(inhalt: &str) -> Result<Vec<u8>, Error> {
    base64::engine::general_purpose::STANDARD
        .decode(inhalt.as_bytes())
        .map_err(|_| validation("content is not base64", "content ist kein base64."))
}

// ---------- contacts and Belege (#204) ----------

/// A contacts file of an Umstieg: what business_partner.import reads, kept until applying.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "UmstiegContactsFile")]
pub struct KontakteEintrag {
    pub name: String,
    pub hash: String,
    pub role: String,
    #[serde(default)]
    pub assignment: Option<BTreeMap<String, String>>,
    #[serde(default)]
    #[serde(rename = "customer_kind")]
    pub kundenart: Option<String>,
    /// Rows that become a new Geschäftspartner.
    pub new: usize,
    /// Rows that match a partner (by USt-IdNr., number or name) already there or earlier in the
    /// file: the partner stays unchanged, nothing is merged.
    pub existing: usize,
    /// Partner number to name: an imported Personenkonto of that number takes the name.
    #[serde(default)]
    pub numbers: BTreeMap<String, String>,
    /// Questions of a DATEV-Format file (a payment term it does not settle): the partner is
    /// created without it.
    #[serde(default)]
    pub questions: Vec<datev::KontaktFrage>,
    /// Bank accounts of the file per partner number: set by applying, through
    /// business_partner.set_bank_details as the person who applies, on new partners only. Part of
    /// the analysis and so of the hash the person applies.
    #[serde(default)]
    pub bank_details: Vec<PartnerBank>,
    /// SHA-256 of the file as added (a DATEV file: the original, not the CSV made from it).
    #[serde(default)]
    pub source_hash: String,
    /// The Actor who added the file.
    #[serde(default)]
    pub uploaded_by: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "UmstiegPartnerBank")]
pub struct PartnerBank {
    pub number: String,
    /// The partner's name as in the file.
    #[serde(default)]
    pub name: String,
    pub iban: String,
    pub bic: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "UmstiegContactsPayload")]
pub struct KontaktePayload {
    pub umstieg_id: Uuid,
    /// The file name, for the messages.
    pub name: String,
    /// kunde or lieferant: required for a CSV file; for a DATEV-Format file only the answer for
    /// Personenkonten whose role the file does not settle.
    #[serde(default)]
    pub role: Option<String>,
    /// The contacts list of the previous program as CSV (columns as business_partner.import reads
    /// them) or a DATEV-Format Debitoren/Kreditoren file, base64. Not written to the Command-Log.
    #[schemars(extend("contentEncoding" = "base64"))]
    pub content: String,
    /// Column name to field or nicht_uebernehmen; absent: proposed from the column names.
    #[serde(default)]
    pub assignment: Option<BTreeMap<String, String>>,
    /// For Kunden: the kundenart of every row without a value of its own.
    #[serde(default)]
    #[serde(rename = "customer_kind")]
    pub kundenart: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "UmstiegContactsAdded")]
pub struct KontakteAufgenommen {
    pub umstieg_id: Uuid,
    pub hash: String,
    pub new: usize,
    pub existing: usize,
    /// What the file does not settle (a payment term): the partner is created without it.
    pub questions: Vec<String>,
}

pub struct KontakteHinzufuegen;

impl Command for KontakteHinzufuegen {
    const NAME: &'static str = "migration.add_contacts";
    const DESCRIPTION: &'static str = "Add the contacts of the previous program to an Umstieg: a CSV file of Kunden or Lieferanten (role), read like business_partner.import, or a DATEV-Format Debitoren/Kreditoren file (Kunden and Lieferanten by the Personenkonto; role answers only the question of a file whose Sachkontenlänge does not say it). The file is stored unchanged with its hash; a row with an error refuses the file. Applying creates the new partners; a row matching a partner already there leaves it unchanged. A partner number equal to an imported Personenkonto gives that Konto its name.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const SECRET: &'static [&'static str] = &["content"];
    type Payload = KontaktePayload;
    type Output = KontakteAufgenommen;
    async fn handle(p: KontaktePayload, ctx: &mut Ctx) -> Result<KontakteAufgenommen, Error> {
        let r = offen(ctx, p.umstieg_id).await?;
        let bytes = base64_lesen(&p.content)?;
        let mut kontakte: Vec<KontakteEintrag> = von(&r.kontakte);
        let mut out = KontakteAufgenommen {
            umstieg_id: r.id,
            hash: hex::encode(Sha256::digest(&bytes)),
            new: 0,
            existing: 0,
            questions: vec![],
        };
        if !(bytes.starts_with(b"\"EXTF\"") || bytes.starts_with(b"\"DTVF\"")) {
            let Some(role) = p.role.clone() else {
                return Err(validation(
                    "role is kunde or lieferant",
                    "role ist kunde oder lieferant.",
                ));
            };
            let e = kontakte_aufnehmen(
                ctx,
                r.id,
                &mut kontakte,
                &p.name,
                &role,
                bytes,
                p.assignment,
                p.kundenart,
                vec![],
                vec![],
                &out.hash,
            )
            .await?;
            (out.new, out.existing) = (e.new, e.existing);
            setzen(ctx, r.id, "kontakte", json!(kontakte)).await?;
            return Ok(out);
        }
        // A DATEV-Format Debitoren/Kreditoren file (#216): split by role into the CSV that
        // business_partner.import reads; the file itself is kept as the evidence.
        let (liste, fragen) = datev::kontakte_lesen(&p.name, &bytes)?;
        let ohne: Vec<&str> = fragen
            .iter()
            .filter(|f| f.frage == "rolle")
            .map(|f| f.konto.as_str())
            .collect();
        let antwort = match p.role.as_deref() {
            Some("kunde") => Some(datev::Partnerart::Debitor),
            Some("lieferant") => Some(datev::Partnerart::Kreditor),
            _ => None,
        };
        if !ohne.is_empty() && antwort.is_none() {
            return Err(validation(
                format!(
                    "{}: the file does not say whether the Personenkonten {} are Kunden or Lieferanten",
                    p.name,
                    ohne.join(", ")
                ),
                format!(
                    "{}: Die Datei sagt nicht, ob die Personenkonten {} Kunden oder Lieferanten sind.",
                    p.name,
                    ohne.join(", ")
                ),
            )
            .next("Add the file again with role kunde or lieferant for them.")
            .next_de("Füge die Datei erneut hinzu und gib dabei an, ob es Kunden oder Lieferanten sind."));
        }
        ablegen(ctx, r.id, bytes, "text/csv").await?;
        let verwalten = ctx.darf("business_partner.set_bank_details").await?;
        for (art, role) in [
            (datev::Partnerart::Debitor, "kunde"),
            (datev::Partnerart::Kreditor, "lieferant"),
        ] {
            let teil: Vec<&datev::Kontakt> = liste.iter().filter(|k| k.rolle.or(antwort) == Some(art)).collect();
            if teil.is_empty() {
                continue;
            }
            let q = |x: &str| format!("\"{}\"", x.replace('"', "\"\""));
            let mut csv = String::from(
                "\u{feff}name;number;street;postal_code;city;land;email_invoice;ust_idnr;steuernummer;zahlungsziel_tage;customer_number;cash_discount_percent\r\n",
            );
            for k in &teil {
                let ziel = k.zahlungsziel_tage.map(|z| z.to_string()).unwrap_or_default();
                let skonto = k.skonto_prozent.map(|z| z.to_string()).unwrap_or_default();
                let felder = [
                    &k.name,
                    &k.konto,
                    &k.strasse,
                    &k.plz,
                    &k.ort,
                    &k.land,
                    &k.email,
                    &k.ust_idnr,
                    &k.steuernummer,
                    &ziel,
                    &k.kundennummer,
                    &skonto,
                ];
                csv += &(felder.map(|x| q(x)).join(";") + "\r\n");
            }
            let zuordnung = [
                "name",
                "number",
                "street",
                "postal_code",
                "city",
                "land",
                "email_invoice",
                "ust_idnr",
                "steuernummer",
                "zahlungsziel_tage",
                "customer_number",
                "cash_discount_percent",
            ]
            .map(|f| (f.to_string(), f.to_string()))
            .into();
            let konten: BTreeSet<&str> = teil.iter().map(|k| k.konto.as_str()).collect();
            let mut eigene: Vec<datev::KontaktFrage> = fragen
                .iter()
                .filter(|f| f.frage != "rolle" && konten.contains(f.konto.as_str()))
                .cloned()
                .collect();
            // The main account (field 49 and its blocks), or the only one; several without a main
            // one, a Konto twice in the file, or an account that is no valid IBAN/BIC are not
            // guessed: asked, the partner is created without an account. Only an Actor who may set
            // bank details carries them over (a bookkeeping key cannot plant a payee for the
            // Inhaber to apply).
            let mut banken: Vec<PartnerBank> = vec![];
            let mut frage = |k: &datev::Kontakt, en: String, de: String| {
                eigene.push(datev::KontaktFrage {
                    konto: k.konto.clone(),
                    frage: "bankverbindung".into(),
                    en,
                    de,
                })
            };
            for k in &teil {
                let haupt: Vec<&datev::Bankverbindung> = k.bankverbindungen.iter().filter(|b| b.haupt).collect();
                let alle: Vec<&datev::Bankverbindung> = k.bankverbindungen.iter().collect();
                let b = match (haupt.as_slice(), alle.as_slice()) {
                    (_, []) => continue,
                    ([b], _) | ([], [b]) => *b,
                    _ => {
                        frage(
                            k,
                            format!(
                                "Konto {}: the file gives several bank accounts without one main account; set the account on the partner",
                                k.konto
                            ),
                            format!(
                                "Konto {}: Die Datei nennt mehrere Bankverbindungen ohne eine Hauptbankverbindung; trage die Bankverbindung beim Geschäftspartner ein.",
                                k.konto
                            ),
                        );
                        continue;
                    }
                };
                if !verwalten {
                    frage(
                        k,
                        format!(
                            "Konto {}: the bank account of the file is taken over only by someone who may change bank details; set it on the partner",
                            k.konto
                        ),
                        format!(
                            "Konto {}: Die Bankverbindung aus der Datei übernimmt nur, wer Bankverbindungen ändern darf; trage sie beim Geschäftspartner ein.",
                            k.konto
                        ),
                    );
                    continue;
                }
                let gueltig = decuma_buchhaltung::bank::iban_gueltig(&b.iban, "IBAN").and_then(|i| {
                    let bic = if b.bic.is_empty() {
                        String::new()
                    } else {
                        decuma_buchhaltung::bank::bic_gueltig(&b.bic)?
                    };
                    Ok((i, bic))
                });
                let Ok((iban, bic)) = gueltig else {
                    frage(
                        k,
                        format!(
                            "Konto {}: the bank account of the file is no valid IBAN or BIC; set it on the partner",
                            k.konto
                        ),
                        format!(
                            "Konto {}: Die Bankverbindung aus der Datei ist keine gültige IBAN oder BIC; trage sie beim Geschäftspartner ein.",
                            k.konto
                        ),
                    );
                    continue;
                };
                if teil.iter().filter(|x| x.konto == k.konto).count() > 1
                    || kontakte
                        .iter()
                        .filter(|e| e.source_hash != out.hash)
                        .any(|e| e.bank_details.iter().any(|x| x.number == k.konto))
                {
                    frage(
                        k,
                        format!(
                            "Konto {}: the number appears more than once in the contacts; set the bank account on the partner",
                            k.konto
                        ),
                        format!(
                            "Konto {}: Die Nummer kommt in den Kontakten mehrfach vor; trage die Bankverbindung beim Geschäftspartner ein.",
                            k.konto
                        ),
                    );
                    continue;
                }
                banken.push(PartnerBank {
                    number: k.konto.clone(),
                    name: k.name.clone(),
                    iban,
                    bic,
                });
            }
            let name = format!(
                "{} ({})",
                p.name,
                if role == "kunde" { "Debitoren" } else { "Kreditoren" }
            );
            let e = kontakte_aufnehmen(
                ctx,
                r.id,
                &mut kontakte,
                &name,
                role,
                csv.into_bytes(),
                Some(zuordnung),
                p.kundenart.clone(),
                eigene,
                banken,
                &out.hash,
            )
            .await?;
            out.new += e.new;
            out.existing += e.existing;
            out.questions
                .extend(e.questions.iter().map(|f| ctx.sprache.pick(&f.en, &f.de).to_string()));
        }
        setzen(ctx, r.id, "kontakte", json!(kontakte)).await?;
        Ok(out)
    }
}

/// Reads a contacts CSV as business_partner.import would (preview), stores it and adds it to the
/// Umstieg's list; the same file again changes nothing.
#[allow(clippy::too_many_arguments)]
async fn kontakte_aufnehmen(
    ctx: &mut Ctx,
    umstieg: Uuid,
    kontakte: &mut Vec<KontakteEintrag>,
    name: &str,
    role: &str,
    bytes: Vec<u8>,
    assignment: Option<BTreeMap<String, String>>,
    kundenart: Option<String>,
    questions: Vec<datev::KontaktFrage>,
    bank_details: Vec<PartnerBank>,
    source_hash: &str,
) -> Result<KontakteEintrag, Error> {
    let hash = hex::encode(Sha256::digest(&bytes));
    // The same CSV from another source file (another IBAN of a DATEV file) is an entry of its own;
    // the same file again replaces its entry when what it carries over changed (an account no
    // longer asked after the other file was taken out).
    if let Some(k) = kontakte
        .iter()
        .find(|k| k.hash == hash && k.source_hash == source_hash && k.bank_details == bank_details)
    {
        return Ok(k.clone());
    }
    kontakte.retain(|k| !(k.hash == hash && k.source_hash == source_hash));
    let content = base64::engine::general_purpose::STANDARD.encode(&bytes);
    let v = ctx
        .ausfuehren(
            "business_partner.import",
            json!({ "content": content, "role": role, "assignment": assignment, "kundenart": kundenart, "preview": true }),
            None,
        )
        .await?;
    let fehler: Vec<String> = v["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|z| z["status"] == "fehler")
        .map(|z| format!("{name} {}: {}", z["zeile"], z["error"].as_str().unwrap_or_default()))
        .collect();
    if !fehler.is_empty() {
        return Err(validation(fehler.join("; "), fehler.join("; "))
            .next("Correct the named rows, or map the columns (assignment) and give the kundenart.")
            .next_de("Berichtige die genannten Zeilen, oder ordne die Spalten zu und gib die Kundenart an."));
    }
    let spalte = |f: &str| {
        v["columns"]
            .as_array()
            .and_then(|c| c.iter().position(|s| s["feld"] == f))
    };
    let mut numbers = BTreeMap::new();
    if let (Some(n), Some(m)) = (spalte("number"), spalte("name")) {
        for z in decuma_buchhaltung::partner::csv_lesen(&bytes).iter().skip(1) {
            if let (Some(nr), Some(name)) = (z.get(n), z.get(m))
                && !nr.trim().is_empty()
            {
                numbers
                    .entry(nr.trim().to_string())
                    .or_insert_with(|| name.trim().to_string());
            }
        }
    }
    let zahl = |k: &str| v[k].as_u64().unwrap_or(0) as usize;
    ablegen(ctx, umstieg, bytes, "text/csv").await?;
    let e = KontakteEintrag {
        name: name.into(),
        hash,
        role: role.into(),
        assignment,
        kundenart,
        new: zahl("neu"),
        existing: zahl("schon_vorhanden"),
        numbers,
        questions,
        bank_details,
        source_hash: source_hash.into(),
        uploaded_by: serde_json::to_value(&ctx.actor).map_err(internal)?,
    };
    kontakte.push(e.clone());
    Ok(e)
}

/// A document of the previous program added to an Umstieg.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "UmstiegBelegFile")]
pub struct BelegEintrag {
    pub name: String,
    pub hash: String,
    #[serde(rename = "media_type")]
    pub medientyp: String,
    pub belegfeld1: String,
    #[serde(rename = "delivery_id")]
    pub einlieferung_id: Uuid,
    /// Imported Buchungen it belongs to (filled by the analysis); none: the file goes to the
    /// Eingang with a Rückfrage when applying.
    #[serde(default)]
    pub buchungen: usize,
    /// A document of a Belegpaket: its GUID, matched with the Beleglink of the Buchungen.
    #[serde(default)]
    pub guid: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "UmstiegBelegeAdded")]
pub struct BelegeAufgenommen {
    /// One document, or each document of a Belegpaket.
    pub belege: Vec<BelegEintrag>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "UmstiegBelegPayload")]
pub struct BelegPayload {
    pub umstieg_id: Uuid,
    /// The file name; without belegfeld1, the name without its extension is the Belegfeld 1.
    pub name: String,
    /// The document (PDF, PNG, JPEG or XML), base64. Not written to the Command-Log.
    #[schemars(extend("contentEncoding" = "base64"))]
    pub content: String,
    /// The Belegfeld 1 (invoice or document number) of the imported Buchungen it belongs to.
    #[serde(default)]
    pub belegfeld1: Option<String>,
}

pub struct BelegHinzufuegen;

impl Command for BelegHinzufuegen {
    const NAME: &'static str = "migration.add_beleg";
    const DESCRIPTION: &'static str = "Only when moving from a previous program (an Umstieg): add a document exported by that program (PDF, PNG, JPEG or XML) to the Umstieg, or a Belegpaket (a ZIP file with one document.xml at its top, as programs export for DATEV). Each is stored unchanged with its hash and, when applying, becomes a Beleg of the imported Buchungen it belongs to: a document of a Belegpaket by the GUID in their Beleglink; a single file by its Belegfeld 1 (given, or the file name without extension) when that names one invoice with its payments or one Buchung only. Any other document goes to the Eingang with a Rückfrage; it is never linked to another Buchung. Another ZIP file is refused: unpack it and add its files one by one. To upload a new Beleg or invoice, use file.store and beleg.deliver.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const SECRET: &'static [&'static str] = &["content"];
    type Payload = BelegPayload;
    type Output = BelegeAufgenommen;
    async fn handle(p: BelegPayload, ctx: &mut Ctx) -> Result<BelegeAufgenommen, Error> {
        let r = offen(ctx, p.umstieg_id).await?;
        let bytes = base64_lesen(&p.content)?;
        let mut belege: Vec<BelegEintrag> = von(&r.belege);
        let dokumente: Vec<(Option<String>, String, Vec<u8>, bool)> = if bytes.starts_with(b"PK") {
            // Only a Belegpaket carries a link to Buchungen (#216); its file is kept as evidence.
            let d = datev::belegpaket(&p.name, &bytes)?;
            ablegen(ctx, r.id, bytes, "application/zip").await?;
            // A document of the package without a GUID: no Belegfeld 1 either, it goes to the Eingang.
            d.into_iter()
                .map(|(g, n, b)| ((!g.is_empty()).then_some(g), n, b, true))
                .collect()
        } else {
            vec![(None, p.name.clone(), bytes, false)]
        };
        let mut out = vec![];
        for (guid, name, bytes, im_paket) in dokumente {
            let medientyp = medientyp(&name, &bytes)?;
            let belegfeld1 = if im_paket {
                String::new()
            } else {
                p.belegfeld1
                    .clone()
                    .unwrap_or_else(|| name.rsplit_once('.').map_or(name.as_str(), |x| x.0).to_string())
                    .trim()
                    .to_string()
            };
            let hash = hex::encode(Sha256::digest(&bytes));
            if let Some(b) = belege.iter().find(|b| b.hash == hash) {
                // The same content once only; the person learns that it was not added again.
                let (en, de) = if b.name == name {
                    (
                        format!("{name} was added before; it is kept once."),
                        format!("{name} ist schon hinzugefügt; er bleibt einmal erhalten."),
                    )
                } else {
                    (
                        format!(
                            "{name} has the same content as {}, added before; it is kept once, as {}.",
                            b.name, b.name
                        ),
                        format!(
                            "{name} hat denselben Inhalt wie {}, das schon hinzugefügt ist; der Beleg bleibt einmal erhalten, als {}.",
                            b.name, b.name
                        ),
                    )
                };
                ctx.warn("migration_beleg_duplicate", &en, &de);
                out.push(b.clone());
                continue;
            }
            let einlieferung_id = ablegen(ctx, r.id, bytes, medientyp).await?;
            let e = BelegEintrag {
                name,
                hash,
                medientyp: medientyp.into(),
                belegfeld1,
                einlieferung_id,
                buchungen: 0,
                guid,
            };
            belege.push(e.clone());
            out.push(e);
        }
        setzen(ctx, r.id, "belege", json!(belege)).await?;
        Ok(BelegeAufgenommen { belege: out })
    }
}

fn medientyp(name: &str, bytes: &[u8]) -> Result<&'static str, Error> {
    Ok(if bytes.starts_with(b"%PDF") {
        "application/pdf"
    } else if bytes.starts_with(b"\x89PNG") {
        "image/png"
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        "image/jpeg"
    } else if bytes.trim_ascii_start().starts_with(b"<") {
        "application/xml"
    } else {
        return Err(validation(
            format!("{name}: a Beleg is a PDF, PNG, JPEG or XML file"),
            format!("{name}: Ein Beleg ist eine PDF-, PNG-, JPEG- oder XML-Datei."),
        )
        .next("Save the document as PDF and add it again.")
        .next_de("Speichere den Beleg als PDF und füge ihn erneut hinzu."));
    })
}

// ---------- Salden ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaldenPayload {
    pub umstieg_id: Uuid,
    /// stichtag: the Summen- und Saldenliste of the old program at the last day of its books, the
    /// comparison of the balance check; eroeffnung: the opening values at the start of the
    /// Wirtschaftsjahr when the files carry none (one Buchung against the Vortragskonto).
    #[serde(rename = "kind")]
    pub art: String,
    pub salden: Vec<Saldo>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SaldenGesetzt {
    pub umstieg_id: Uuid,
    pub konten: usize,
}

pub struct SaldenSetzen;

impl Command for SaldenSetzen {
    const NAME: &'static str = "migration.set_balances";
    const DESCRIPTION: &'static str = "Give the balances of the old program: the Summen- und Saldenliste at the cut (stichtag), or the opening values at the start of the Wirtschaftsjahr (eroeffnung; Soll must equal Haben).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = SaldenPayload;
    type Output = SaldenGesetzt;
    async fn handle(p: SaldenPayload, ctx: &mut Ctx) -> Result<SaldenGesetzt, Error> {
        let r = offen(ctx, p.umstieg_id).await?;
        let mut m: BTreeMap<String, Betrag> = BTreeMap::new();
        for s in &p.salden {
            if s.saldo.scale() > 2 {
                return Err(validation(
                    format!("Konto {}: {} has more than two decimals", s.konto, s.saldo),
                    format!("Konto {}: {} hat mehr als zwei Nachkommastellen.", s.konto, s.saldo),
                ));
            }
            if m.insert(s.konto.clone(), s.saldo).is_some() {
                return Err(validation(
                    format!("Konto {} appears twice", s.konto),
                    format!("Das Konto {} steht zweimal in der Liste.", s.konto),
                ));
            }
        }
        let feld = match p.art.as_str() {
            "stichtag" => "salden",
            "eroeffnung" => {
                eroeffnung_pruefen(&m, ctx.sprache)?;
                "eroeffnung"
            }
            _ => {
                return Err(validation(
                    "art is stichtag or eroeffnung",
                    "art ist stichtag oder eroeffnung.",
                ));
            }
        };
        setzen(ctx, r.id, feld, json!(m)).await?;
        Ok(SaldenGesetzt {
            umstieg_id: r.id,
            konten: m.len(),
        })
    }
}

/// Weg C of the kb: the opening values are taken only when Soll equals Haben, so that the
/// Vortragskonto has no balance afterwards (ja-wechsel-016, -017 nr 4).
pub fn eroeffnung_pruefen(m: &BTreeMap<String, Betrag>, sp: Sprache) -> Result<(), Error> {
    let soll: Betrag = m.values().filter(|b| b.is_sign_positive()).copied().sum();
    let haben: Betrag = -m.values().filter(|b| b.is_sign_negative()).copied().sum::<Betrag>();
    if soll != haben {
        return Err(validation(
            format!("the opening values do not balance: Soll {soll}, Haben {haben}"),
            format!(
                "Die Eröffnungswerte gehen nicht auf: Soll {}, Haben {}.",
                sp.eur(soll),
                sp.eur(haben)
            ),
        )
        .next("Enter every balance of the list at the cut-off date; Soll and Haben must be equal.")
        .next_de("Trag alle Salden der Liste zum Stichtag ein; Soll und Haben müssen gleich sein."));
    }
    Ok(())
}

/// The Buchung of opening values taken over (kb Weg C): every balance against the Vortragskonto, so
/// the Vortragskonto shows both sides and ends at zero. Refused when Soll and Haben differ
/// (ja-wechsel-017 nr 4) or when only Bankkonten would be carried forward (nr 3).
pub fn saldenuebernahme(
    m: &BTreeMap<String, Betrag>,
    vortrag: &str,
    bank: &[String],
    sp: Sprache,
) -> Result<Vec<Zeile>, Error> {
    eroeffnung_pruefen(m, sp)?;
    let werte: Vec<(&String, &Betrag)> = m.iter().filter(|(_, b)| !b.is_zero()).collect();
    if werte.iter().all(|(k, _)| bank.contains(k)) {
        return Err(validation(
            "a Saldenvortrag of the Bankkonto alone leaves a balance on the Vortragskonto that no position shows",
            "Ein Vortrag nur des Bankkontos ließe auf dem Vortragskonto einen Saldo stehen, der in keinem Posten erscheint.",
        )
        .next("Take over all balances at the cut-off date against the Vortragskonto in one Buchung, or record the year from its start.")
        .next_de("Alle Salden zum Stichtag in einer Buchung gegen das Vortragskonto übernehmen oder das Jahr ab Beginn erfassen"));
    }
    let soll: Betrag = werte
        .iter()
        .filter(|(_, b)| b.is_sign_positive())
        .map(|(_, b)| **b)
        .sum();
    let mut zeilen: Vec<Zeile> = werte
        .iter()
        .map(|(k, b)| {
            zeile(
                k,
                if b.is_sign_positive() {
                    Seite::Soll
                } else {
                    Seite::Haben
                },
                b.abs(),
            )
        })
        .collect();
    zeilen.push(zeile(vortrag, Seite::Haben, soll));
    zeilen.push(zeile(vortrag, Seite::Soll, soll));
    Ok(zeilen)
}

// ---------- Antworten ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "UmstiegZuordnenPayload")]
pub struct ZuordnenPayload {
    pub umstieg_id: Uuid,
    /// A BU-Schlüssel of the files, or
    #[serde(default)]
    pub bu: Option<String>,
    /// an account of the old program with an automatic function.
    #[serde(default)]
    pub konto: Option<String>,
    /// The own Steuerschlüssel; none: no tax (a key without tax meaning, an account without
    /// automatic function).
    #[serde(default)]
    pub steuerschluessel: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "UmstiegZugeordnet")]
pub struct Zugeordnet {
    pub umstieg_id: Uuid,
}

pub struct Zuordnen;

impl Command for Zuordnen {
    const NAME: &'static str = "migration.assign";
    const DESCRIPTION: &'static str = "Answer a mapping question of an Umstieg: the own Steuerschlüssel of a BU-Schlüssel, or of an account with an automatic function in the old program (none: no tax). The answer is remembered for the next file of the Betrieb.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ZuordnenPayload;
    type Output = Zugeordnet;
    async fn handle(p: ZuordnenPayload, ctx: &mut Ctx) -> Result<Zugeordnet, Error> {
        let r = offen(ctx, p.umstieg_id).await?;
        let (art, schluessel) = match (&p.bu, &p.konto) {
            (Some(b), None) => ("bu", b.clone()),
            (None, Some(k)) => ("konto", k.clone()),
            _ => return Err(validation("give either bu or konto", "Gib entweder bu oder konto an.")),
        };
        if let Some(k) = &p.steuerschluessel {
            let plan = journal::plan(ctx, r.betrieb_id, r.beginn, true).await?;
            plan.regel(k)?;
        }
        sqlx::query(
            "insert into umstieg_zuordnung (mandant_id, betrieb_id, art, schluessel, steuerschluessel, am)
             values ($1, $2, $3, $4, $5, $6)
             on conflict (betrieb_id, art, schluessel) do update set steuerschluessel = excluded.steuerschluessel, am = excluded.am",
        )
        .bind(ctx.target.id())
        .bind(r.betrieb_id)
        .bind(art)
        .bind(&schluessel)
        .bind(&p.steuerschluessel)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Zugeordnet { umstieg_id: r.id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KontoPayload {
    pub umstieg_id: Uuid,
    /// An account of the files that the Kontenrahmen does not know.
    pub konto: String,
    /// aktiv, passiv, eigenkapital, ertrag, aufwand or steuer.
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
}

pub struct KontoFestlegen;

impl Command for KontoFestlegen {
    const NAME: &'static str = "migration.set_konto";
    const DESCRIPTION: &'static str = "Name an account of the files that the Kontenrahmen does not know: it becomes an own Konto with this kind and label when the Umstieg is applied.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = KontoPayload;
    type Output = Zugeordnet;
    async fn handle(p: KontoPayload, ctx: &mut Ctx) -> Result<Zugeordnet, Error> {
        let r = offen(ctx, p.umstieg_id).await?;
        if p.bezeichnung.trim().is_empty() {
            return Err(validation("give the Konto a label", "Gib dem Konto eine Bezeichnung."));
        }
        let mut k: BTreeMap<String, KontoAntwort> = von(&r.konten);
        k.insert(
            p.konto,
            KontoAntwort {
                art: p.art,
                bezeichnung: p.bezeichnung.trim().into(),
            },
        );
        setzen(ctx, r.id, "konten", json!(k)).await?;
        Ok(Zugeordnet { umstieg_id: r.id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZeilePayload {
    pub umstieg_id: Uuid,
    /// The file name and the line number as the analysis shows them.
    #[serde(rename = "file")]
    pub datei: String,
    pub zeile: usize,
    /// For a line with a tax key and two Sachkonten: the one that bears the net amount.
    #[serde(default)]
    pub nettokonto: Option<String>,
    /// For a gross amount that does not divide evenly: the tax of the line as the old program
    /// booked it.
    #[serde(default)]
    pub steuer: Option<Betrag>,
    /// For an invoice whose Belegfeld 2 gives no due date: its due date.
    #[serde(default)]
    pub due_date: Option<NaiveDate>,
}

pub struct ZeileBeantworten;

impl Command for ZeileBeantworten {
    const NAME: &'static str = "migration.answer_row";
    const DESCRIPTION: &'static str = "Answer the question of one line of an Umstieg: which account bears the net amount, the tax of a gross amount that does not divide evenly, or the due date of an invoice.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ZeilePayload;
    type Output = Zugeordnet;
    async fn handle(p: ZeilePayload, ctx: &mut Ctx) -> Result<Zugeordnet, Error> {
        let r = offen(ctx, p.umstieg_id).await?;
        let mut a: BTreeMap<String, datev::Antwort> = von(&r.antworten);
        a.insert(
            format!("{}:{}", p.datei, p.zeile),
            datev::Antwort {
                nettokonto: p.nettokonto,
                steuer: p.steuer,
                due_date: p.due_date,
            },
        );
        setzen(ctx, r.id, "antworten", json!(a)).await?;
        Ok(Zugeordnet { umstieg_id: r.id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DifferenzPayload {
    pub umstieg_id: Uuid,
    pub konto: String,
    /// Why the difference is right; it stays in the Command-Log.
    #[serde(rename = "rationale")]
    pub begruendung: String,
}

pub struct DifferenzAkzeptieren;

impl Command for DifferenzAkzeptieren {
    const NAME: &'static str = "migration.accept_difference";
    const DESCRIPTION: &'static str = "Accept the difference of one Konto between the old program's balance and the balance after the import, with a typed reason (kept in the Command-Log).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = DifferenzPayload;
    type Output = Zugeordnet;
    async fn handle(p: DifferenzPayload, ctx: &mut Ctx) -> Result<Zugeordnet, Error> {
        let r = offen(ctx, p.umstieg_id).await?;
        if p.begruendung.trim().len() < 5 {
            return Err(validation(
                "a difference is accepted only with a reason",
                "Eine Differenz wird nur mit Begründung akzeptiert.",
            )
            .next("Say in a sentence why the balance differs.")
            .next_de("Sag in einem Satz, warum der Saldo abweicht."));
        }
        let mut a: BTreeMap<String, String> = von(&r.akzeptiert);
        a.insert(p.konto, p.begruendung.trim().into());
        setzen(ctx, r.id, "akzeptiert", json!(a)).await?;
        Ok(Zugeordnet { umstieg_id: r.id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "UmstiegMeldungPayload")]
pub struct MeldungPayload {
    pub umstieg_id: Uuid,
    /// The Meldung of a Voranmeldungszeitraum before the cut, as the analysis names it.
    pub meldung: String,
    /// extern_abgegeben (then uebermittelt_am, transferticket and werte as transmitted) or
    /// nicht_abgegeben (the period stays open and is filed from Decuma).
    #[serde(rename = "answer")]
    pub antwort: String,
    #[serde(default)]
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: Option<NaiveDate>,
    #[serde(default)]
    pub transferticket: Option<String>,
    #[serde(default)]
    pub werte: BTreeMap<String, String>,
}

pub struct MeldungBeantworten;

impl Command for MeldungBeantworten {
    const NAME: &'static str = "migration.answer_filing";
    const DESCRIPTION: &'static str = "Say for a Voranmeldungszeitraum before the cut whether its Voranmeldung was filed with the old program (extern_abgegeben, with date, Transferticket and values; recorded and festgeschrieben when the Umstieg is applied) or not (nicht_abgegeben).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = MeldungPayload;
    type Output = Zugeordnet;
    async fn handle(p: MeldungPayload, ctx: &mut Ctx) -> Result<Zugeordnet, Error> {
        let r = offen(ctx, p.umstieg_id).await?;
        match p.antwort.as_str() {
            "nicht_abgegeben" => {}
            "extern_abgegeben"
                if p.uebermittelt_am.is_some() && p.transferticket.as_deref().is_some_and(|t| !t.trim().is_empty()) => {
            }
            "extern_abgegeben" => {
                return Err(validation(
                    "extern_abgegeben needs uebermittelt_am and transferticket",
                    "Für „extern abgegeben“ fehlen Übermittlungsdatum und Transferticket.",
                ));
            }
            _ => {
                return Err(validation(
                    "antwort is extern_abgegeben or nicht_abgegeben",
                    "antwort ist extern_abgegeben oder nicht_abgegeben.",
                ));
            }
        }
        let a = analysieren(ctx, &r).await?;
        if !a.analyse.meldungen.iter().any(|m| m.meldung == p.meldung) {
            return Err(validation(
                format!("{} is no Voranmeldungszeitraum before the cut", p.meldung),
                format!("{} ist kein Voranmeldungszeitraum vor dem Stichtag.", p.meldung),
            ));
        }
        let mut m: BTreeMap<String, MeldungAntwort> = von(&r.meldungen);
        m.insert(
            p.meldung,
            MeldungAntwort {
                antwort: p.antwort,
                uebermittelt_am: p.uebermittelt_am,
                transferticket: p.transferticket,
                werte: p.werte,
            },
        );
        setzen(ctx, r.id, "meldungen", json!(m)).await?;
        Ok(Zugeordnet { umstieg_id: r.id })
    }
}

/// What the DATEV-Format does not carry: the rows of the checklist (kb "Was das Format nicht
/// trägt"; issue #126), each with its screen.
const CHECKLISTE: [(&str, &str, &str); 6] = [
    (
        "anlagen",
        "Anlagevermögen ins Anlagenverzeichnis übernehmen",
        "#/auswertungen/anlagen",
    ),
    (
        "serien",
        "Wiederkehrende Rechnungen neu anlegen",
        "#/einnahmen/wiederkehrend/neu",
    ),
    (
        "rechnungsnummer",
        "Nächste Rechnungsnummer festlegen",
        "#/einnahmen/rechnungen/angaben",
    ),
    (
        "produkte",
        "Produkte und Leistungen anlegen",
        "#/einnahmen/produkte/neu",
    ),
    (
        "dauerfrist",
        "Dauerfristverlängerung und Sondervorauszahlung des Jahres erfassen",
        "#/steuern/einstellungen",
    ),
    (
        "kontoauszug",
        "Ersten Kontoauszug nach dem Stichtag einlesen",
        "#/konto/unternehmen/bank",
    ),
];

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChecklistePayload {
    pub umstieg_id: Uuid,
    pub punkt: String,
    /// erledigt or spaeter.
    #[serde(rename = "state")]
    pub zustand: String,
}

pub struct ChecklisteSetzen;

impl Command for ChecklisteSetzen {
    const NAME: &'static str = "migration.set_checklist";
    const DESCRIPTION: &'static str = "Mark a row of the Umstieg checklist (what the export of the old program does not hold) as erledigt or spaeter.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ChecklistePayload;
    type Output = Zugeordnet;
    async fn handle(p: ChecklistePayload, ctx: &mut Ctx) -> Result<Zugeordnet, Error> {
        let r = laden(ctx, p.umstieg_id).await?;
        if !CHECKLISTE.iter().any(|c| c.0 == p.punkt) || !["erledigt", "spaeter"].contains(&p.zustand.as_str()) {
            return Err(validation(
                format!(
                    "punkt is one of {}; zustand erledigt or spaeter",
                    CHECKLISTE.map(|c| c.0).join(", ")
                ),
                format!(
                    "punkt ist einer von {}; zustand erledigt oder spaeter.",
                    CHECKLISTE.map(|c| c.0).join(", ")
                ),
            ));
        }
        let mut c: BTreeMap<String, String> = von(&r.checkliste);
        c.insert(p.punkt, p.zustand);
        setzen(ctx, r.id, "checkliste", json!(c)).await?;
        Ok(Zugeordnet { umstieg_id: r.id })
    }
}

// ---------- Analyse ----------

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct DateiInfo {
    pub name: String,
    pub hash: String,
    pub kennzeichen: String,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    #[serde(rename = "rows")]
    pub zeilen: usize,
    pub sachkontenrahmen: Option<String>,
    pub festschreibung_laut_datei: bool,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "UmstiegRueckfrage")]
pub struct Rueckfrage {
    /// bu (a BU-Schlüssel without own Steuerschlüssel), konto_steuer (an account with a tax
    /// meaning, used without a key: automatic function in the old program?), konto (an account the
    /// Kontenrahmen does not know), zeile (a line: net account or tax).
    #[serde(rename = "kind")]
    pub art: String,
    pub schluessel: String,
    #[serde(rename = "file")]
    pub datei: Option<String>,
    pub zeile: Option<usize>,
    pub text: String,
    /// Lines it concerns.
    #[serde(rename = "rows")]
    pub zeilen: usize,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
// The OpenAPI name: `Problem` is the refusal of RFC 9457.
#[schemars(rename = "UmstiegProblem")]
pub struct Problem {
    #[serde(rename = "file")]
    pub datei: String,
    pub zeile: Option<usize>,
    pub text: String,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct SaldoZeile {
    pub konto: String,
    #[serde(rename = "name")]
    pub bezeichnung: Option<String>,
    /// The balance of the old program (Summen- und Saldenliste).
    pub alt: Option<Betrag>,
    /// The balance after the import.
    pub neu: Betrag,
    #[serde(rename = "difference")]
    pub differenz: Betrag,
    /// gleich, akzeptiert or offen.
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct MeldungZeile {
    pub meldung: String,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    /// Recomputed from the imported Buchungen.
    pub umsatzsteuer: Betrag,
    pub vorsteuer: Betrag,
    /// extern_abgegeben, nicht_abgegeben, bereits_erfasst (recorded or transmitted before) or
    /// none (unanswered).
    #[serde(rename = "answer")]
    pub antwort: Option<String>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "UmstiegBestaetigung")]
pub struct Bestaetigung {
    /// The BU-Schlüssel or the account.
    pub schluessel: String,
    pub gemerkt: String,
    #[serde(rename = "table")]
    pub tabelle: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Punkt {
    pub punkt: String,
    pub text: String,
    pub link: String,
    /// offen, erledigt or spaeter.
    #[serde(rename = "state")]
    pub zustand: String,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Analyse {
    pub umstieg_id: Uuid,
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "start")]
    pub beginn: NaiveDate,
    pub stichtag: NaiveDate,
    /// offen, angewendet or zurueckgenommen.
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "files")]
    pub dateien: Vec<DateiInfo>,
    pub buchungen: usize,
    pub kontenrahmen: String,
    /// Own Konten created when applying.
    pub neue_konten: Vec<String>,
    #[serde(rename = "questions")]
    pub rueckfragen: Vec<Rueckfrage>,
    #[serde(rename = "problems")]
    pub probleme: Vec<Problem>,
    pub salden: Vec<SaldoZeile>,
    pub offene_differenzen: usize,
    pub summe_soll: Betrag,
    pub summe_haben: Betrag,
    /// The opening entries of the files (against a Vortragskonto).
    pub eroeffnung: Option<datev::Eroeffnung>,
    pub meldungen: Vec<MeldungZeile>,
    // Internal: kb steuerschluessel-und-automatikkonten-im-datev-format.md
    /// Remembered answers that differ from the table of the year: they stay in force and are listed
    /// for confirmation.
    pub zur_bestaetigung: Vec<Bestaetigung>,
    #[serde(rename = "checklist")]
    pub checkliste: Vec<Punkt>,
    /// The contacts files; applying creates `contacts_new` partners.
    pub contacts: Vec<KontakteEintrag>,
    pub contacts_new: usize,
    pub contacts_existing: usize,
    /// The documents; `belege_linked` hang at an imported Buchung, `belege_to_inbox` go to the
    /// Eingang with a Rückfrage.
    pub belege: Vec<BelegEintrag>,
    pub belege_linked: usize,
    pub belege_to_inbox: usize,
    /// Invoices on Personenkonten not settled by an imported payment of the same Belegfeld 1: they
    /// become Offene Posten when applying.
    pub open_items: usize,
    /// Nothing is open: the Umstieg can be applied.
    #[serde(rename = "ready")]
    pub bereit: bool,
    /// Over the state of the analysis; migration.apply carries it.
    pub analyse_hash: String,
}

/// A Buchung to post when applying.
struct Entwurf {
    datum: NaiveDate,
    text: String,
    zeilen: Vec<Zeile>,
    herkunft: Value,
}

struct Stand {
    analyse: Analyse,
    entwuerfe: Vec<Entwurf>,
    konten_neu: Vec<(String, String, String)>,
    dateien: Vec<DateiEintrag>,
}

/// Belegfeld 2 of a line, for the question.
fn stapel_b2(stapel: &[(String, datev::Stapel)], name: &str, nr: usize) -> String {
    stapel
        .iter()
        .find(|s| s.0 == name)
        .and_then(|s| s.1.zeilen.iter().find(|z| z.nr == nr))
        .map(|z| z.belegfeld2.clone())
        .unwrap_or_default()
}

/// The drafts a document belongs to: by the GUID of their Beleglink (a document of a Belegpaket),
/// else by Belegfeld 1 when it names one invoice (with its payments) or one Buchung only; none:
/// the document goes to the Eingang (kb "Folgen für die Übernahme von Belegen").
fn beleg_ziele(entwuerfe: &[Entwurf], b: &BelegEintrag) -> Vec<usize> {
    if let Some(g) = &b.guid {
        return (0..entwuerfe.len())
            .filter(|i| entwuerfe[*i].herkunft["beleglink_guid"] == g.as_str())
            .collect();
    }
    let t: Vec<usize> = (0..entwuerfe.len())
        .filter(|i| belegfeld_von(&entwuerfe[*i], &b.belegfeld1))
        .collect();
    let rechnungen = t
        .iter()
        .filter(|i| entwuerfe[**i].herkunft["open_item"]["kind"] != "payment")
        .count();
    if rechnungen == 1 || t.len() == 1 { t } else { vec![] }
}

/// The draft carries this Belegfeld 1: on its own line, or on one of the opening lines.
fn belegfeld_von(e: &Entwurf, feld: &str) -> bool {
    !feld.is_empty()
        && (e.herkunft["belegfeld1"] == feld
            || e.herkunft["eroeffnung"]
                .as_array()
                .is_some_and(|l| l.iter().any(|x| x["belegfeld1"] == feld)))
}

/// An amount with two decimals and without a negative zero, as the analysis shows it.
fn cent(b: Betrag) -> Betrag {
    let mut b = if b.is_zero() { Betrag::ZERO } else { b };
    b.rescale(2);
    b
}

fn zeile(konto: &str, seite: Seite, betrag: Betrag) -> Zeile {
    Zeile {
        konto: konto.into(),
        seite,
        betrag,
        steuerschluessel: None,
        steuerschluessel_ab: None,
        rolle: None,
        meldedatum: None,
        bei_zahlung: false,
        leistung_meldedatum: None,
        kostenstelle_id: None,
    }
}

/// The treatment the Mandant gave for a key or an account, read from the product's Steuerschlüssel:
/// no rate is no tax, tax owed by the recipient (Erwerb, § 13b UStG) comes on top, else gross.
fn behandlung_von(plan: &Plan, k: &str) -> Option<datev::Behandlung> {
    let r = plan.regel(k).ok()?;
    let betrag = match (r.satz, r.steuer_schuldet.as_deref()) {
        (None, _) => datev::Betragsart::Ohne,
        (Some(_), Some("empfaenger")) => datev::Betragsart::Aufgeschlagen,
        _ => datev::Betragsart::Brutto,
    };
    Some(datev::Behandlung {
        schluessel: k.into(),
        satz: r.satz.unwrap_or_default(),
        betrag,
        ohne_vorsteuer: false,
    })
}

/// The Zuordnung of a Betrieb on a day: the table of the year (rule data art `datev`; without one
/// every key and account with a function is asked) with the Mandant's answers over it, the keys
/// and accounts answered "no tax", whether a table of accounts holds, and the answers that differ from it.
#[allow(clippy::type_complexity)]
async fn zuordnung(
    ctx: &mut Ctx,
    betrieb: Uuid,
    plan: &Plan,
    tag: NaiveDate,
) -> Result<
    (
        Zuordnung,
        BTreeSet<String>,
        BTreeSet<String>,
        bool,
        Vec<(String, String, String)>,
    ),
    Error,
> {
    let tabelle = decuma_buchhaltung::regeln::version(ctx, "datev", "schluessel", tag)
        .await
        .ok();
    let mut zu = match &tabelle {
        Some(v) => datev::tabelle(&v.inhalt, &plan.version.kennung),
        None => Zuordnung {
            aufhebung: ["40".to_string()].into(),
            ..Default::default()
        },
    };
    // A table of the year with its accounts (2025 has the keys only: every account with a
    // function is asked, kb section "Steuerschlüssel 2025").
    let konten_da = !zu.automatik.is_empty();
    let rows: Vec<(String, String, Option<String>)> =
        sqlx::query_as("select art, schluessel, steuerschluessel from umstieg_zuordnung where betrieb_id = $1")
            .bind(betrieb)
            .fetch_all(ctx.db())
            .await?;
    // Keys answered "no tax" and accounts answered "no automatic function".
    let (mut bu_ohne, mut konto_ohne) = (BTreeSet::new(), BTreeSet::new());
    let (mut bu, mut konto) = (vec![], vec![]);
    for (art, s, k) in rows {
        match (art.as_str(), k.and_then(|k| behandlung_von(plan, &k))) {
            ("bu", Some(b)) => bu.push((s, b)),
            ("bu", None) => {
                bu_ohne.insert(s);
            }
            (_, Some(b)) => konto.push((s, b)),
            (_, None) => {
                zu.automatik.remove(&s);
                konto_ohne.insert(s);
            }
        }
    }
    let abweichend = datev::gemerkt_anwenden(&mut zu, bu, konto);
    Ok((zu, bu_ohne, konto_ohne, konten_da, abweichend))
}

async fn analysieren(ctx: &mut Ctx, r: &Row) -> Result<Stand, Error> {
    let sp = ctx.sprache;
    let stichtag = r.beginn.pred_opt().unwrap_or(r.beginn);
    let jahr_beginn = wj_beginn(if r.art == "jahresbeginn" { r.beginn } else { stichtag });
    let plan = journal::plan(ctx, r.betrieb_id, jahr_beginn, true).await?;
    let (zu, bu_ohne, konto_ohne, tabelle_da, abweichend) = zuordnung(ctx, r.betrieb_id, &plan, jahr_beginn).await?;
    let dateien: Vec<DateiEintrag> = von(&r.dateien);
    let antworten: BTreeMap<String, datev::Antwort> = von(&r.antworten);
    let konten_antwort: BTreeMap<String, KontoAntwort> = von(&r.konten);
    let vortrag: BTreeSet<String> = plan
        .konten
        .values()
        .filter(|k| k.art == "vortrag")
        .map(|k| k.nummer.clone())
        .collect();
    let ablage = ctx.services.get::<Ablage>()?;
    let Target::Mandant(mandant) = ctx.target else {
        return Err(internal("an Umstieg belongs to a Mandant"));
    };
    let mut info = vec![];
    let mut stapel = vec![];
    for d in &dateien {
        let h: decuma_belege::Hash = hex::decode(&d.hash)
            .ok()
            .and_then(|v| v.try_into().ok())
            .ok_or_else(|| internal("stored hash"))?;
        let (_, bytes) = ablage.lesen(ctx.db(), mandant, &h).await?;
        let st = datev::lesen(&d.name, &bytes)?;
        info.push(DateiInfo {
            name: d.name.clone(),
            hash: d.hash.clone(),
            kennzeichen: st.vorlauf.kennzeichen.clone(),
            von: st.vorlauf.von,
            bis: st.vorlauf.bis,
            zeilen: st.zeilen.len(),
            sachkontenrahmen: st.vorlauf.sachkontenrahmen.clone(),
            festschreibung_laut_datei: st.festschreibung_laut_datei(),
        });
        stapel.push((d.name.clone(), st));
    }
    // Warnings of the files against the Mandant (kb: a hint is warned about, never reinterpreted).
    let kr = plan.version.kennung.trim_start_matches("skr").to_string();
    for (name, st) in &stapel {
        if let Some(h) = &st.vorlauf.sachkontenrahmen
            && *h != kr
        {
            ctx.warn(
                "kontenrahmen_differs",
                &format!("{name} names Kontenrahmen {h}; the Betrieb keeps SKR{kr}. Nothing is converted."),
                &format!("{name} nennt den Kontenrahmen {h}; der Betrieb führt SKR{kr}. Umgerechnet wird nichts."),
            );
        }
    }
    let mut folge: Vec<(NaiveDate, NaiveDate)> = stapel.iter().map(|(_, s)| (s.vorlauf.von, s.vorlauf.bis)).collect();
    folge.sort();
    for w in folge.windows(2) {
        if w[1].0 <= w[0].1 {
            ctx.warn(
                "batches_overlap",
                &format!(
                    "two batches overlap ({} to {} and {} to {}); check for Buchungen read twice",
                    w[0].0, w[0].1, w[1].0, w[1].1
                ),
                &format!(
                    "Zwei Stapel überschneiden sich ({} bis {} und {} bis {}); prüfe, ob Buchungen doppelt stehen.",
                    sp.tag(w[0].0),
                    sp.tag(w[0].1),
                    sp.tag(w[1].0),
                    sp.tag(w[1].1)
                ),
            );
        } else if w[1].0 > w[0].1.succ_opt().unwrap_or(w[0].1) {
            ctx.warn(
                "gap_between_batches",
                &format!(
                    "no batch covers {} to {}",
                    w[0].1.succ_opt().unwrap_or(w[0].1),
                    w[1].0.pred_opt().unwrap_or(w[1].0)
                ),
                &format!(
                    "Kein Stapel deckt {} bis {}.",
                    sp.tag(w[0].1.succ_opt().unwrap_or(w[0].1)),
                    sp.tag(w[1].0.pred_opt().unwrap_or(w[1].0))
                ),
            );
        }
    }

    let mut rueckfragen: BTreeMap<(String, String), Rueckfrage> = BTreeMap::new();
    let mut frage = |art: &str, schluessel: &str, datei: Option<&str>, zeile: Option<usize>, text: String| {
        rueckfragen
            .entry((
                art.to_string(),
                format!("{schluessel}:{}:{}", datei.unwrap_or(""), zeile.unwrap_or(0)),
            ))
            .and_modify(|q| q.zeilen += 1)
            .or_insert(Rueckfrage {
                art: art.into(),
                schluessel: schluessel.into(),
                datei: datei.map(String::from),
                zeile,
                text,
                zeilen: 1,
            });
    };
    // Offene Posten of the files (#216): lines on Personenkonten as invoice or payment; an invoice
    // still open whose Belegfeld 2 is a key instead of a due date is asked for its due date.
    let mut posten: BTreeMap<(String, usize), datev::Posten> = BTreeMap::new();
    for (name, st) in &stapel {
        for p in datev::posten(&st.zeilen, st.vorlauf.sachkontenlaenge) {
            posten.insert((name.clone(), p.nr), p);
        }
    }
    let alle_posten: Vec<datev::Posten> = posten.values().cloned().collect();
    let noch_offen: BTreeSet<(String, String)> = datev::offen(&alle_posten).into_iter().map(|o| (o.0, o.1)).collect();
    for ((name, nr), p) in posten.iter_mut() {
        if let Some(f) = antworten.get(&format!("{name}:{nr}")).and_then(|a| a.due_date) {
            p.faelligkeit = Some(f);
        } else if p.frage() && noch_offen.contains(&(p.personenkonto.clone(), p.belegfeld1.clone())) {
            frage(
                "due_date",
                &p.belegfeld1,
                Some(name),
                Some(*nr),
                sp.pick(
                    &format!(
                        "Invoice {} on Konto {}: Belegfeld 2 ({}) gives no due date; give the due date",
                        p.belegfeld1,
                        p.personenkonto,
                        stapel_b2(&stapel, name, *nr)
                    ),
                    &format!(
                        "Rechnung {} auf Konto {}: Belegfeld 2 ({}) nennt keine Fälligkeit; gib die Fälligkeit an.",
                        p.belegfeld1,
                        p.personenkonto,
                        stapel_b2(&stapel, name, *nr)
                    ),
                )
                .into(),
            );
        }
    }
    let open_items = noch_offen.len();
    let mut probleme = vec![];
    let mut entwuerfe = vec![];
    let mut konten_neu: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut alle_zeilen = vec![];
    let mut eb: (Vec<Zeile>, Vec<Value>, NaiveDate) = (vec![], vec![], NaiveDate::MAX);
    for (name, st) in &stapel {
        for z in &st.zeilen {
            alle_zeilen.push(z.clone());
            let eroeffnet = vortrag.contains(&z.soll) || vortrag.contains(&z.haben);
            let ausserhalb = if r.art == "jahresbeginn" {
                !eroeffnet
            } else {
                z.datum > stichtag || z.datum < jahr_beginn
            };
            if ausserhalb {
                probleme.push(Problem {
                    datei: name.clone(),
                    zeile: Some(z.nr),
                    text: sp
                        .pick(
                            &format!(
                                "Buchung of {} lies outside the books taken over ({} to {})",
                                z.datum, jahr_beginn, stichtag
                            ),
                            &format!(
                                "Die Buchung vom {} liegt außerhalb der übernommenen Bücher ({} bis {}).",
                                sp.tag(z.datum),
                                sp.tag(jahr_beginn),
                                sp.tag(stichtag)
                            ),
                        )
                        .into(),
                    naechster_schritt: sp
                        .pick(
                            "Export only the period up to the cut.",
                            "Exportiere nur den Zeitraum bis zum Stichtag.",
                        )
                        .into(),
                });
                continue;
            }
            // Accounts: of the Kontenplan, a Personenkonto (own Konto, kind by its number), or an
            // own Konto the Mandant names.
            let mut fehlt = false;
            for k in [&z.soll, &z.haben] {
                if plan.konten.contains_key(k) || konten_neu.contains_key(k) {
                    continue;
                }
                if k.len() == 5 {
                    let art = if k.as_str() < "70000" { "aktiv" } else { "passiv" };
                    konten_neu.insert(k.clone(), (art.into(), format!("Personenkonto {k}")));
                } else if let Some(a) = konten_antwort.get(k) {
                    konten_neu.insert(k.clone(), (a.art.clone(), a.bezeichnung.clone()));
                } else {
                    fehlt = true;
                    frage(
                        "konto",
                        k,
                        None,
                        None,
                        sp.pick(
                            &format!("Konto {k} is not in the Kontenrahmen: give its kind and label"),
                            &format!("Das Konto {k} steht nicht im Kontenrahmen: gib Art und Bezeichnung an."),
                        )
                        .into(),
                    );
                }
            }
            let mut z2 = z.clone();
            if bu_ohne.contains(&z2.bu) {
                z2.bu.clear();
            }
            // An account with a tax meaning used without a key may carry an automatic function in
            // the old program: the Mandant says which (the format does not carry it).
            if z2.bu.is_empty() && !eroeffnet {
                for k in [&z.soll, &z.haben] {
                    // With a table of the year an account outside it has no function; a tax Konto
                    // addressed directly is always asked.
                    let steuerlich = plan
                        .konten
                        .get(k)
                        .is_some_and(|x| x.art == "steuer" || (!tabelle_da && x.steuerschluessel.is_some()));
                    if steuerlich && !zu.automatik.contains_key(k) && !konto_ohne.contains(k) {
                        fehlt = true;
                        frage(
                            "konto_steuer",
                            k,
                            None,
                            None,
                            sp.pick(
                                &format!("Konto {k} has a tax meaning: was it an account with automatic function in the old program, and with which Steuerschlüssel?"),
                                &format!("Das Konto {k} hat eine steuerliche Bedeutung: War es im bisherigen Programm ein Automatikkonto, und mit welchem Steuerschlüssel?"),
                            )
                            .into(),
                        );
                    }
                }
            }
            if fehlt {
                continue;
            }
            let antwort = antworten.get(&format!("{name}:{}", z.nr));
            let st_ = match datev::steuer(&z2, &zu, 4, antwort) {
                Ok(s) => s,
                Err(o) => {
                    let (en, de) = o.text();
                    match o {
                        datev::Offen::SchluesselUnbekannt { bu } => frage("bu", &bu, None, None, sp.pick(&en, &de).into()),
                        datev::Offen::KontoUnbekannt { konto } => frage("konto_steuer", &konto, None, None, sp.pick(&en, &de).into()),
                        datev::Offen::NettokontoOffen | datev::Offen::RundungOffen => {
                            frage("zeile", &z.nr.to_string(), Some(name), Some(z.nr), sp.pick(&en, &de).into())
                        }
                        _ => probleme.push(Problem {
                            datei: name.clone(),
                            zeile: Some(z.nr),
                            text: sp.pick(&en, &de).into(),
                            naechster_schritt: sp
                                .pick(
                                    "Book the line without this key in the previous program and export again.",
                                    "Buche die Zeile im bisherigen Programm ohne diesen Schlüssel und exportiere erneut.",
                                )
                                .into(),
                        }),
                    }
                    continue;
                }
            };
            let zeilen = match st_ {
                None => vec![
                    zeile(&z.soll, Seite::Soll, z.betrag),
                    zeile(&z.haben, Seite::Haben, z.betrag),
                ],
                // The own Steuerschlüssel must exist and carry the rate the table names (none has
                // 7 percent under § 13b Abs. 2 UStG other than Nr. 1, none is UST_0): else asked.
                Some(s)
                    if plan
                        .regel(&s.eigener_schluessel)
                        .map_or(true, |r| r.satz.is_some_and(|x| x != s.satz)) =>
                {
                    let (art, k) = if z.bu.is_empty() {
                        ("konto_steuer", &s.konto)
                    } else {
                        ("bu", &z.bu)
                    };
                    frage(
                        art,
                        k,
                        None,
                        None,
                        sp.pick(
                            &format!("BU-Schlüssel {} means {} percent; Steuerschlüssel {} has another rate or does not exist", z.bu, datev::satz_text(s.satz), s.eigener_schluessel),
                            &format!("Der BU-Schlüssel {} steht für {} Prozent; den Steuerschlüssel {} mit diesem Satz gibt es nicht.", z.bu, datev::satz_text(s.satz), s.eigener_schluessel),
                        )
                        .into(),
                    );
                    continue;
                }
                Some(s) => {
                    let seite = if s.konto == z.soll { Seite::Soll } else { Seite::Haben };
                    let gegen = if s.konto == z.soll { &z.haben } else { &z.soll };
                    // The deciding day of an imported line is its Belegdatum, for the comparison with
                    // the Meldungen filed before only: no period before the cut is filed from Decuma
                    // (vor_dem_stichtag).
                    let t = Tage {
                        leistung: Some(z.datum),
                        rechnung: Some(z.datum),
                        erhalten: Some(z.datum),
                        eingang: Some(z.datum),
                    };
                    // The base with the tax of the table: gross, on top or none alike; the
                    // counter account takes what the derived lines leave open.
                    let basis = Basis {
                        konto: s.konto.clone(),
                        seite,
                        betrag: s.netto,
                        ist_brutto: false,
                        // Tax the recipient owes is computed from the base, never typed (the
                        // journal refuses a typed one); the table's rate is the key's.
                        steuer: (!plan
                            .regel(&s.eigener_schluessel)
                            .is_ok_and(|r| r.steuer_schuldet.as_deref() == Some("empfaenger")))
                        .then_some(s.steuer),
                        schluessel: s.eigener_schluessel.clone(),
                        vorsteuer_abziehbar: s.vorsteuer_abziehbar,
                        kostenstelle_id: None,
                    };
                    match journal::ableiten(&plan, &basis, &t) {
                        Ok(a) => {
                            let mut v = a.zeilen;
                            let offen = journal::saldo(&v);
                            v.push(zeile(
                                gegen,
                                if offen > Betrag::ZERO {
                                    Seite::Haben
                                } else {
                                    Seite::Soll
                                },
                                offen.abs(),
                            ));
                            v
                        }
                        Err(e) => {
                            probleme.push(Problem {
                                datei: name.clone(),
                                zeile: Some(z.nr),
                                text: e.detail(sp).into(),
                                naechster_schritt: e.next_step(sp).into(),
                            });
                            continue;
                        }
                    }
                }
            };
            // The opening entries go into one Buchung against the Vortragskonto (kb jahreswechsel:
            // the Vortragskonto is the counter account of a complete opening, never of one Konto).
            if eroeffnet {
                eb.0.extend(zeilen);
                eb.1.push(json!({ "datei": name, "zeile": z.nr, "belegfeld1": z.belegfeld1 }));
                eb.2 = eb.2.min(z.datum);
                continue;
            }
            entwuerfe.push(Entwurf {
                datum: z.datum,
                text: if z.text.is_empty() { format!("Übernahme {name} Zeile {}", z.nr) } else { z.text.clone() },
                zeilen,
                herkunft: json!({ "umstieg_id": r.id, "datei": name, "zeile": z.nr, "belegfeld1": z.belegfeld1, "generalumkehr": z.generalumkehr, "bu": z.bu,
                    "beleglink_guid": z.beleglink_guid,
                    "open_item": posten.get(&(name.clone(), z.nr)).map(|p| json!({
                        "kind": if p.zahlung { "payment" } else { "invoice" },
                        "konto": p.personenkonto,
                        "art": p.partnerart,
                        "due_date": p.faelligkeit,
                        "amount": p.betrag,
                        "counter": if z.soll == p.personenkonto { &z.haben } else { &z.soll },
                    })) }),
            });
        }
    }
    if !eb.0.is_empty() {
        entwuerfe.insert(
            0,
            Entwurf {
                datum: eb.2,
                text: "Eröffnungswerte aus der bisherigen Buchführung".into(),
                zeilen: eb.0,
                herkunft: json!({ "umstieg_id": r.id, "eroeffnung": eb.1 }),
            },
        );
    }
    // Opening values typed (Weg C, ja-wechsel-016): one Buchung against the Vortragskonto.
    let eroeffnung_liste: Option<BTreeMap<String, Betrag>> = r.eroeffnung.as_ref().map(von);
    if let Some(m) = &eroeffnung_liste {
        let vk = vortrag.iter().next().cloned().unwrap_or_else(|| "9000".into());
        for k in m.keys() {
            if plan.konten.contains_key(k) || konten_neu.contains_key(k) {
                continue;
            }
            if k.len() == 5 {
                let art = if k.as_str() < "70000" { "aktiv" } else { "passiv" };
                konten_neu.insert(k.clone(), (art.into(), format!("Personenkonto {k}")));
            } else if let Some(a) = konten_antwort.get(k) {
                konten_neu.insert(k.clone(), (a.art.clone(), a.bezeichnung.clone()));
            } else {
                frage(
                    "konto",
                    k,
                    None,
                    None,
                    sp.pick(
                        &format!("Konto {k} is not in the Kontenrahmen: give its kind and label"),
                        &format!("Das Konto {k} steht nicht im Kontenrahmen: gib Art und Bezeichnung an."),
                    )
                    .into(),
                );
            }
        }
        let bank: Vec<String> = plan.konto_der_rolle("bank").into_iter().collect();
        match saldenuebernahme(m, &vk, &bank, sp) {
            Ok(zeilen) => entwuerfe.insert(
                0,
                Entwurf {
                    datum: jahr_beginn,
                    text: "Eröffnungswerte aus der bisherigen Buchführung".into(),
                    zeilen,
                    herkunft: json!({ "umstieg_id": r.id, "eroeffnung": true }),
                },
            ),
            Err(e) => probleme.push(Problem {
                datei: String::new(),
                zeile: None,
                text: e.detail(sp).into(),
                naechster_schritt: e.next_step(sp).into(),
            }),
        }
    }
    let eroeffnung = (!stapel.is_empty()).then(|| datev::eroeffnung(&alle_zeilen, &vortrag));
    if let Some(e) = &eroeffnung {
        if e.buchungen > 0 && !e.vollstaendig {
            ctx.warn(
                "opening_incomplete",
                &format!("the Vortragskonten do not cancel out (balance {}): the opening is incomplete; no balancing Buchung is made", e.summe),
                &format!("Die Vortragskonten heben sich nicht auf (Saldo {}): Die Eröffnung ist unvollständig; es wird keine Ausgleichsbuchung erzeugt.", sp.eur(e.summe)),
            );
        }
        let erstes_jahr = decuma_buchhaltung::taetigkeit_beginn(ctx)
            .await?
            .is_some_and(|b| b >= jahr_beginn);
        if datev::anfangsbestand_fehlt(e, erstes_jahr) && eroeffnung_liste.is_none() {
            probleme.push(Problem {
                datei: String::new(),
                zeile: None,
                text: sp
                    .pick(
                        "the files carry no opening balances; the format holds none of its own",
                        "Die Dateien enthalten keine Eröffnungswerte; das Format trägt keine eigenen.",
                    )
                    .into(),
                naechster_schritt: sp
                    .pick(
                        "Give the opening values at the start of the Wirtschaftsjahr (migration.set_balances, art eroeffnung) from the closing balance of the previous year.",
                        "Gib die Eröffnungswerte zum Beginn des Wirtschaftsjahrs aus der Schlussbilanz des Vorjahrs an.",
                    )
                    .into(),
            });
        }
    }
    // Balance check against the old program's list.
    let mut neu: BTreeMap<String, Betrag> = BTreeMap::new();
    let (mut summe_soll, mut summe_haben) = (Betrag::ZERO, Betrag::ZERO);
    // The same report basis as the SuSa (journal::verkehr), the Generalumkehr included.
    for e in &entwuerfe {
        let gu = e.herkunft["generalumkehr"] == json!(true);
        for z in &e.zeilen {
            let (so, ha) = journal::verkehr(z.seite, z.betrag, gu);
            *neu.entry(z.konto.clone()).or_default() += so - ha;
            summe_soll += so;
            summe_haben += ha;
        }
    }
    let alt: Option<BTreeMap<String, Betrag>> = r.salden.as_ref().map(von);
    let akzeptiert: BTreeMap<String, String> = von(&r.akzeptiert);
    let mut salden = vec![];
    if let Some(alt) = &alt {
        let konten: BTreeSet<&String> = alt.keys().chain(neu.keys()).collect();
        for k in konten {
            let (a, n) = (alt.get(k).copied(), neu.get(k).copied().unwrap_or_default());
            if a.is_none() && n.is_zero() {
                continue;
            }
            let d = n - a.unwrap_or_default();
            let zustand = if d.is_zero() {
                "gleich"
            } else if akzeptiert.contains_key(k) {
                "akzeptiert"
            } else {
                "offen"
            };
            salden.push(SaldoZeile {
                konto: k.clone(),
                bezeichnung: plan
                    .konten
                    .get(k)
                    .map(|x| x.bezeichnung.clone())
                    .or_else(|| konten_neu.get(k).map(|x| x.1.clone())),
                alt: a.map(cent),
                neu: cent(n),
                differenz: cent(d),
                zustand: zustand.into(),
                begruendung: akzeptiert.get(k).cloned().filter(|_| zustand == "akzeptiert"),
            });
        }
    }
    let offene_differenzen = salden.iter().filter(|s| s.zustand == "offen").count();
    // The Voranmeldungszeiträume before the cut, with the tax recomputed from the import.
    let verlauf = Verlauf::laden(ctx).await?;
    let antworten_m: BTreeMap<String, MeldungAntwort> = von(&r.meldungen);
    // A period recorded or transmitted already (an earlier Umstieg, taken back) keeps its record.
    let gemeldet: BTreeSet<String> = sqlx::query_scalar(
        "select distinct u.meldung from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
         where u.meldungsart = 'umsatzsteuer_voranmeldung'",
    )
    .fetch_all(ctx.db())
    .await?
    .into_iter()
    .collect();
    let meldungen: Vec<MeldungZeile> = if r.art == "jahresbeginn" {
        vec![]
    } else {
        crate::zeitraeume(&verlauf, jahr_beginn.year())
            .into_iter()
            .filter(|z| z.bis <= stichtag)
            .map(|z| {
                let summe = |rolle: journal::Rolle| -> Betrag {
                    entwuerfe
                        .iter()
                        .flat_map(|e| &e.zeilen)
                        .filter(|x| {
                            x.rolle == Some(rolle) && x.meldedatum.is_some_and(|d| (z.von..=z.bis).contains(&d))
                        })
                        .map(|x| if x.seite == Seite::Haben { x.betrag } else { -x.betrag })
                        .sum()
                };
                let name = crate::name(&z);
                MeldungZeile {
                    antwort: if gemeldet.contains(&name) {
                        Some("bereits_erfasst".into())
                    } else {
                        antworten_m.get(&name).map(|a| a.antwort.clone())
                    },
                    meldung: name,
                    von: z.von,
                    bis: z.bis,
                    umsatzsteuer: cent(summe(journal::Rolle::Steuer)),
                    vorsteuer: cent(-summe(journal::Rolle::Vorsteuer)),
                }
            })
            .collect()
    };
    let checkliste_s: BTreeMap<String, String> = von(&r.checkliste);
    let checkliste = CHECKLISTE
        .iter()
        .map(|(p, t, l)| Punkt {
            punkt: (*p).into(),
            text: (*t).into(),
            link: (*l).into(),
            zustand: checkliste_s.get(*p).cloned().unwrap_or_else(|| "offen".into()),
        })
        .collect();
    let rueckfragen: Vec<Rueckfrage> = rueckfragen.into_values().collect();
    let contacts: Vec<KontakteEintrag> = von(&r.kontakte);
    for k in &contacts {
        for (nr, name) in &k.numbers {
            if let Some(x) = konten_neu.get_mut(nr) {
                x.1 = name.clone();
            }
        }
    }
    let mut belege: Vec<BelegEintrag> = von(&r.belege);
    for b in &mut belege {
        b.buchungen = beleg_ziele(&entwuerfe, b).len();
    }
    let belege_linked = belege.iter().filter(|b| b.buchungen > 0).count();
    // At the start of the Wirtschaftsjahr the opening values from the annual accounts are the
    // evidence themselves: the same list a second time would prove nothing.
    let opening_only = r.art == "jahresbeginn" && stapel.is_empty() && eroeffnung_liste.is_some();
    if alt.is_none() && !opening_only && (!stapel.is_empty() || eroeffnung_liste.is_some()) {
        probleme.push(Problem {
            datei: String::new(),
            zeile: None,
            text: sp
                .pick(
                    "the balances of the old program at the cut are missing",
                    "Die Salden des bisherigen Programms zum Stichtag fehlen.",
                )
                .into(),
            naechster_schritt: sp
                .pick(
                    "Give the Summen- und Saldenliste at the cut (migration.set_balances, art stichtag).",
                    "Gib die Summen- und Saldenliste zum Stichtag an.",
                )
                .into(),
        });
    }
    let bereit = !stapel.is_empty() || eroeffnung_liste.is_some();
    let bereit = bereit
        && rueckfragen.is_empty()
        && probleme.is_empty()
        && (alt.is_some() || opening_only)
        && offene_differenzen == 0
        && meldungen.iter().all(|m| m.antwort.is_some());
    let mut analyse = Analyse {
        umstieg_id: r.id,
        art: r.art.clone(),
        beginn: r.beginn,
        stichtag,
        zustand: r.zustand.clone(),
        dateien: info,
        buchungen: entwuerfe.len(),
        kontenrahmen: plan.version.kennung.to_uppercase(),
        neue_konten: konten_neu.keys().cloned().collect(),
        rueckfragen,
        probleme,
        salden,
        offene_differenzen,
        summe_soll,
        summe_haben,
        eroeffnung,
        meldungen,
        zur_bestaetigung: abweichend
            .into_iter()
            .map(|(schluessel, gemerkt, tabelle)| Bestaetigung {
                schluessel,
                gemerkt,
                tabelle,
            })
            .collect(),
        checkliste,
        contacts_new: contacts.iter().map(|k| k.new).sum(),
        contacts_existing: contacts.iter().map(|k| k.existing).sum(),
        contacts,
        belege_to_inbox: belege.len() - belege_linked,
        belege_linked,
        belege,
        open_items,
        bereit,
        analyse_hash: String::new(),
    };
    // The hash covers what applying depends on, not the checklist.
    let mut h = serde_json::to_value(&analyse).map_err(internal)?;
    if let Some(o) = h.as_object_mut() {
        o.remove("checklist");
        o.remove("state");
    }
    h["antworten_meldungen"] = json!(antworten_m);
    h["zuordnung"] = json!(zu);
    analyse.analyse_hash = hex::encode(Sha256::digest(h.to_string().as_bytes()));
    Ok(Stand {
        analyse,
        entwuerfe,
        konten_neu: konten_neu.into_iter().map(|(k, (a, b))| (k, a, b)).collect(),
        dateien,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "UmstiegIdPayload")]
pub struct IdPayload {
    pub umstieg_id: Uuid,
}

pub struct AnalyseLesen;

impl Command for AnalyseLesen {
    const NAME: &'static str = "migration.analysis";
    const DESCRIPTION: &'static str = "The analysis of an Umstieg, without posting: files, period, Buchungen, Konten, mapping questions, lines to correct, the balance check against the old program's list, the Voranmeldungszeiträume before the cut and the checklist; analyse_hash for migration.apply.";
    const KIND: Kind = Kind::Query;
    type Payload = IdPayload;
    type Output = Analyse;
    async fn handle(p: IdPayload, ctx: &mut Ctx) -> Result<Analyse, Error> {
        let r = laden(ctx, p.umstieg_id).await?;
        Ok(analysieren(ctx, &r).await?.analyse)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct UmstiegKurz {
    pub umstieg_id: Uuid,
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "start")]
    pub beginn: NaiveDate,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "files")]
    pub dateien: usize,
}

pub use decuma_commands::chain::Leer;

pub struct Liste;

impl Command for Liste {
    const NAME: &'static str = "migration.list";
    const DESCRIPTION: &'static str = "The Umstiege of the Mandant, newest first.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<UmstiegKurz>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<UmstiegKurz>, Error> {
        let rows: Vec<(Uuid, String, NaiveDate, String, Value)> =
            sqlx::query_as("select id, art, beginn, zustand, dateien from umstieg order by erstellt_am desc")
                .fetch_all(ctx.db())
                .await?;
        Ok(rows
            .into_iter()
            .map(|(id, art, beginn, zustand, d)| UmstiegKurz {
                umstieg_id: id,
                art,
                beginn,
                zustand,
                dateien: d.as_array().map_or(0, Vec::len),
            })
            .collect())
    }
}

// ---------- anwenden, zurücknehmen ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnwendenPayload {
    pub umstieg_id: Uuid,
    /// The analyse_hash of migration.analysis that the person looked at.
    pub analyse_hash: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Angewendet {
    pub umstieg_id: Uuid,
    pub buchungen: usize,
    pub konten_angelegt: usize,
    /// Meldungen recorded as extern abgegeben.
    pub meldungen_erfasst: Vec<String>,
    pub contacts_created: usize,
    pub belege_linked: usize,
    pub belege_to_inbox: usize,
}

pub struct Anwenden;

impl Command for Anwenden {
    const NAME: &'static str = "migration.apply";
    const DESCRIPTION: &'static str = "Apply an Umstieg in one step, bound to the hash of its analysis: own Konten, every Buchung (with the imported file as its Beleg) and the Meldungen filed before. Only a person of the Mandant gives it; refused while a question, a difference or a period is open, or when the analysis changed.";
    // Marked like the Freigabe: a person of the Mandant with the Freigabe capability, never a
    // program, whatever the Freigaberichtlinie says.
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    const FREIGABE_ORT: Option<&'static str> = Some("#/konto/unternehmen/umstieg/anwenden");
    type Payload = AnwendenPayload;
    type Output = Angewendet;
    async fn handle(p: AnwendenPayload, ctx: &mut Ctx) -> Result<Angewendet, Error> {
        let r = offen(ctx, p.umstieg_id).await?;
        let s = analysieren(ctx, &r).await?;
        let a = &s.analyse;
        if a.analyse_hash != p.analyse_hash {
            return Err(conflict(
                "the analysis changed since it was read",
                "Die Analyse hat sich geändert, seit sie gelesen wurde.",
                "Look at the analysis again and apply again.",
                "Analyse neu ansehen und erneut anwenden",
            ));
        }
        if a.offene_differenzen > 0 {
            let k: Vec<&str> = a
                .salden
                .iter()
                .filter(|x| x.zustand == "offen")
                .map(|x| x.konto.as_str())
                .collect();
            return Err(conflict(
                format!("balances differ from the old program on Konto {}", k.join(", ")),
                format!("Die Salden weichen vom bisherigen Programm ab: Konto {}.", k.join(", ")),
                "Clear up the difference or accept it with a reason.",
                "Differenz klären oder mit Begründung akzeptieren",
            ));
        }
        if !a.rueckfragen.is_empty() || !a.probleme.is_empty() {
            return Err(conflict(
                format!(
                    "{} Rückfragen and {} lines are open",
                    a.rueckfragen.len(),
                    a.probleme.len()
                ),
                format!(
                    "{} Rückfragen und {} Zeilen sind offen.",
                    a.rueckfragen.len(),
                    a.probleme.len()
                ),
                "Answer the Rückfragen of the analysis and correct the named lines.",
                "Beantworte die Rückfragen der Analyse und berichtige die genannten Zeilen.",
            ));
        }
        if let Some(m) = a.meldungen.iter().find(|m| m.antwort.is_none()) {
            return Err(conflict(
                format!("the period {} has no answer: filed elsewhere or not", m.meldung),
                format!(
                    "Für den Zeitraum {} fehlt die Antwort, ob die Voranmeldung abgegeben wurde.",
                    m.meldung
                ),
                "Answer every period before the cut (migration.answer_filing).",
                "Beantworte jeden Zeitraum vor dem Stichtag.",
            ));
        }
        if !a.bereit {
            return Err(conflict(
                "the Umstieg is not complete: a file or the balance list of the old program is missing",
                "Der Umstieg ist nicht vollständig: Es fehlt eine Datei oder die Saldenliste des bisherigen Programms.",
                "Add the files and the Summen- und Saldenliste at the cut.",
                "Füge die Dateien und die Summen- und Saldenliste zum Stichtag hinzu.",
            ));
        }
        let ablage = ctx.services.get::<Ablage>()?;
        let Target::Mandant(mandant) = ctx.target else {
            return Err(internal("an Umstieg belongs to a Mandant"));
        };
        let mut partner: Vec<Value> = vec![];
        let mut bank_rows: Vec<i64> = vec![];
        for k in &a.contacts {
            let (_, bytes) = ablage.lesen(ctx.db(), mandant, &hash_von(&k.hash)?).await?;
            let v = ctx
                .ausfuehren(
                    "business_partner.import",
                    json!({ "content": base64::engine::general_purpose::STANDARD.encode(bytes), "role": k.role,
                        "assignment": k.assignment, "kundenart": k.kundenart, "preview": false }),
                    None,
                )
                .await?;
            let neu: Vec<Value> = v["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|z| z["status"] == "neu")
                .map(|z| z["business_partner_id"].clone())
                .collect();
            // Bank accounts only on the partners this file creates, through the administration
            // Command as the person who applies (an existing partner keeps its account).
            let ids: Vec<Uuid> = von(&json!(neu));
            for b in &k.bank_details {
                let id: Option<Uuid> =
                    sqlx::query_scalar("select id from geschaeftspartner where nummer = $1 and id = any($2)")
                        .bind(&b.number)
                        .bind(&ids)
                        .fetch_optional(ctx.db())
                        .await?;
                if let Some(id) = id {
                    ctx.ausfuehren_begruendet(
                        "business_partner.set_bank_details",
                        json!({ "business_partner_id": id, "iban": b.iban, "bic": b.bic }),
                        &format!(
                            "Umstieg: Bankverbindung aus der Datei {} (SHA-256 {}), hinzugefügt von {}",
                            k.name, k.source_hash, k.uploaded_by
                        ),
                    )
                    .await?;
                    // The row this apply wrote: take back removes an account only while it holds.
                    let nr: i64 = sqlx::query_scalar(
                        "select max(nr) from geschaeftspartner_bankverbindung where geschaeftspartner_id = $1",
                    )
                    .bind(id)
                    .fetch_one(ctx.db())
                    .await?;
                    bank_rows.push(nr);
                }
            }
            partner.extend(neu);
        }
        for (k, art, bez) in &s.konten_neu {
            ctx.ausfuehren(
                "konto.create",
                json!({ "betrieb_id": r.betrieb_id, "number": k, "kind": art, "name": bez }),
                None,
            )
            .await?;
        }
        // The imported files are the evidence of their Buchungen where no document exists.
        let seiten: Vec<Vec<u8>> = s.dateien.iter().filter_map(|d| hex::decode(&d.hash).ok()).collect();
        let beleg = if seiten.is_empty() {
            let e = journal::EigenbelegEingabe {
                begruendung: "Eröffnungswerte aus der Schlussbilanz der bisherigen Buchführung".into(),
                empfaenger: "eigener Betrieb".into(),
                zweck: "Übernahme der Salden beim Umstieg".into(),
            };
            let summe = s
                .entwuerfe
                .first()
                .map(|e| {
                    e.zeilen
                        .iter()
                        .filter(|z| z.seite == Seite::Soll)
                        .map(|z| z.betrag)
                        .sum()
                })
                .unwrap_or_default();
            journal::eigenbeleg_anlegen(ctx, &e, r.beginn, summe, None).await?
        } else {
            journal::neuer_beleg(
                ctx,
                &seiten,
                s.dateien.first().map(|d| d.einlieferung_id),
                None,
                None,
                &[],
                None,
            )
            .await?
        };
        // The documents: a Beleg each, at every Buchung of its Belegfeld 1, or in the Eingang with a
        // Rückfrage when no imported Buchung carries it (never at another one).
        let mut dokumente = vec![];
        let mut vorgaenge = vec![];
        for b in &a.belege {
            let seite = hash_von(&b.hash)?.to_vec();
            if b.buchungen > 0 {
                let id = journal::neuer_beleg(ctx, &[seite], Some(b.einlieferung_id), None, None, &[], None).await?;
                dokumente.push((beleg_ziele(&s.entwuerfe, b), id));
            } else {
                let v = decuma_buchhaltung::eingang::vorgang_anlegen(ctx, r.betrieb_id).await?;
                journal::neuer_beleg(ctx, &[seite], Some(b.einlieferung_id), Some(v), None, &[], None).await?;
                decuma_buchhaltung::eingang::rueckfrage_anlegen(
                    ctx,
                    v,
                    "migration_beleg_without_buchung",
                    &["book", "assign"],
                    json!({
                        "frage_de": format!("Den Beleg {} ordnet keine übernommene Buchung eindeutig zu (Belegfeld {}). Buchen oder einer Buchung zuordnen?", b.name, b.belegfeld1),
                        "frage_en": format!("No imported Buchung alone carries the document {} (Belegfeld {}). Book it, or assign it to a Buchung?", b.name, b.belegfeld1),
                        "zeile": b.name,
                    }),
                )
                .await?;
                vorgaenge.push(v);
            }
        }
        let mut ids = vec![];
        let mut gebucht: Vec<(Uuid, NaiveDate, Value, Value)> = vec![];
        for (i, e) in s.entwuerfe.into_iter().enumerate() {
            let mut belege = vec![beleg];
            belege.extend(dokumente.iter().filter(|d| d.0.contains(&i)).map(|d| d.1));
            let plan = journal::plan(ctx, r.betrieb_id, e.datum, true).await?;
            let (id, _) = journal::buchen(
                ctx,
                &plan,
                Neu {
                    betrieb: r.betrieb_id,
                    datum: e.datum,
                    text: e.text,
                    zeilen: e.zeilen,
                    belege,
                    vorgang: None,
                    storno_von: None,
                    korrektur_von: None,
                    erfassung: Some(json!({ "umstieg": e.herkunft })),
                },
            )
            .await?;
            // The Generalumkehr of the file: the lines keep the sides of its Kennzeichen, the mark
            // makes the reports lower the turnover totals (same side, minus; datev-zeile-020).
            if e.herkunft["generalumkehr"] == json!(true) {
                sqlx::query("insert into buchung_generalumkehr (mandant_id, buchung_id) values ($1, $2)")
                    .bind(ctx.target.id())
                    .bind(id)
                    .execute(ctx.db())
                    .await?;
            }
            ids.push(id);
            if e.herkunft["open_item"].is_object() {
                gebucht.push((
                    id,
                    e.datum,
                    e.herkunft["belegfeld1"].clone(),
                    e.herkunft["open_item"].clone(),
                ));
            }
        }
        // Imported payments settle the invoice on the same Personenkonto with the same Belegfeld 1
        // (kb: Belegfeld 1 is the key of the settlement); the rest stays open (#216).
        let rechnung = |konto: &Value, feld: &Value| {
            gebucht
                .iter()
                .find(|g| g.3["kind"] == "invoice" && g.3["konto"] == *konto && g.2 == *feld && feld != "")
                .map(|g| g.0)
        };
        for (id, datum, feld, o) in gebucht.iter().filter(|g| g.3["kind"] == "payment") {
            let Some(posten) = rechnung(&o["konto"], feld) else {
                continue;
            };
            let plan = journal::plan(ctx, r.betrieb_id, *datum, true).await?;
            let gegen = o["counter"].as_str().unwrap_or_default();
            let weg = match plan.konten.get(gegen).and_then(|k| k.rolle.as_deref()) {
                Some("bank") => "bank",
                Some("kasse") => "bar",
                _ => "verrechnung",
            };
            sqlx::query(
                "insert into zahlung (mandant_id, id, buchung_id, posten_id, art, betrag, datum, weg, konto, angelegt_am)
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            )
            .bind(ctx.target.id())
            .bind(Uuid::new_v4())
            .bind(id)
            .bind(posten)
            .bind(if o["art"] == "debitor" { "forderung" } else { "verbindlichkeit" })
            .bind(o["amount"].as_str().and_then(|b| b.parse::<Betrag>().ok()).unwrap_or_default())
            .bind(datum)
            .bind(weg)
            .bind(gegen)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
        let antworten: BTreeMap<String, MeldungAntwort> = von(&r.meldungen);
        let mut erfasst = vec![];
        let erfassen: BTreeSet<&str> = a
            .meldungen
            .iter()
            .filter(|m| m.antwort.as_deref() == Some("extern_abgegeben"))
            .map(|m| m.meldung.as_str())
            .collect();
        for (meldung, m) in antworten.iter().filter(|(k, _)| erfassen.contains(k.as_str())) {
            ctx.ausfuehren(
                    "filing.record_external",
                    json!({ "meldung": meldung, "transmitted_on": m.uebermittelt_am, "transferticket": m.transferticket, "werte": m.werte }),
                    None,
                )
                .await?;
            erfasst.push(meldung.clone());
        }
        sqlx::query("update umstieg set zustand = 'angewendet', buchungen = $2, analyse_hash = $3, angewendet_am = $4, angelegt = $5 where id = $1")
            .bind(r.id)
            .bind(&ids)
            .bind(&p.analyse_hash)
            .bind(ctx.now)
            .bind(json!({ "partner": partner, "vorgaenge": vorgaenge, "bank_rows": bank_rows }))
            .execute(ctx.db())
            .await?;
        ctx.emit(
            "migration.applied",
            json!({ "umstieg_id": r.id, "buchungen": ids.len() }),
        );
        Ok(Angewendet {
            umstieg_id: r.id,
            buchungen: ids.len(),
            konten_angelegt: s.konten_neu.len(),
            meldungen_erfasst: erfasst,
            contacts_created: partner.len(),
            belege_linked: a.belege_linked,
            belege_to_inbox: a.belege_to_inbox,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "UmstiegZuruecknehmenPayload")]
pub struct ZuruecknehmenPayload {
    pub umstieg_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "UmstiegZurueckgenommen")]
pub struct Zurueckgenommen {
    pub umstieg_id: Uuid,
    pub stornos: usize,
}

pub struct Zuruecknehmen;

impl Command for Zuruecknehmen {
    const NAME: &'static str = "migration.roll_back";
    const DESCRIPTION: &'static str = "Take back an applied Umstieg as a whole: a Storno of every Buchung it posted, as long as no Meldung of Decuma builds on them. A corrected file is then imported anew.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Sammelkorrektur);
    type Payload = ZuruecknehmenPayload;
    type Output = Zurueckgenommen;
    async fn handle(p: ZuruecknehmenPayload, ctx: &mut Ctx) -> Result<Zurueckgenommen, Error> {
        let r = laden(ctx, p.umstieg_id).await?;
        if r.zustand != "angewendet" {
            return Err(conflict(
                "only an applied Umstieg is taken back",
                "Zurückgenommen wird nur ein angewendeter Umstieg.",
                "Nothing to take back.",
                "Es gibt nichts zurückzunehmen.",
            ));
        }
        // A Meldung of Decuma (released or transmitted, not a record of one filed elsewhere)
        // whose period holds an imported Buchung builds on the import.
        let stichtag = r.beginn.pred_opt().unwrap_or(r.beginn);
        let freigaben: Vec<String> = sqlx::query_scalar(
            "select distinct meldung from meldung_freigabe where erstellt_am > (select angewendet_am from umstieg where id = $1)",
        )
        .bind(r.id)
        .fetch_all(ctx.db())
        .await?;
        let tage: Vec<NaiveDate> = sqlx::query_scalar("select datum from buchung where id = any($1) and datum <= $2")
            .bind(&r.buchungen)
            .bind(stichtag)
            .fetch_all(ctx.db())
            .await?;
        let bauend = freigaben.into_iter().find(|m| {
            tage.iter().any(|d| {
                *m == format!("ustva-{}-{:02}", d.year(), d.month())
                    || *m == format!("ustva-{}-Q{}", d.year(), (d.month() - 1) / 3 + 1)
            })
        });
        if let Some(m) = bauend {
            return Err(conflict(
                format!("the Meldung {m} of Decuma builds on Buchungen of this Umstieg"),
                format!(
                    "Die {} baut auf Buchungen dieses Umstiegs auf.",
                    crate::meldung_name(&m)
                ),
                "Correct single Buchungen by Storno instead; the Umstieg as a whole stays.",
                "Berichtige stattdessen einzelne Buchungen mit Storno; der Umstieg als Ganzes bleibt.",
            ));
        }
        let mut n = 0;
        for id in r.buchungen.iter().rev() {
            journal::stornieren(ctx, *id).await?;
            n += 1;
        }
        // What applying created besides Buchungen: its partners go (archived when something else
        // refers to them meanwhile), its Vorgänge in the Eingang are closed. The stored files stay
        // as evidence (GoBD), at reversed Buchungen only.
        let partner: Vec<Uuid> = von(&r.angelegt["partner"]);
        // An account set by applying is removed with a row of its own while it is still the one
        // that holds (an account an administrator set since stays; this Command is no
        // administration). The rows are insert-only, so such a partner is archived, not deleted.
        let bank_rows: Vec<i64> = von(&r.angelegt["bank_rows"]);
        sqlx::query(
            "insert into geschaeftspartner_bankverbindung (mandant_id, id, geschaeftspartner_id, iban, bic, actor, angelegt_am)
             select $2, gen_random_uuid(), g.id, null, null, $3, $4 from geschaeftspartner g
             where g.id = any($1) and (select max(nr) from geschaeftspartner_bankverbindung x
               where x.geschaeftspartner_id = g.id) = any($5)",
        )
        .bind(&partner)
        .bind(ctx.target.id())
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
        .bind(ctx.now)
        .bind(&bank_rows)
        .execute(ctx.db())
        .await?;
        sqlx::query(
            "delete from geschaeftspartner g where id = any($1)
               and not exists (select 1 from rechnung x where x.kunde_id = g.id)
               and not exists (select 1 from angebot x where x.kunde_id = g.id)
               and not exists (select 1 from serie x where x.kunde_id = g.id)
               and not exists (select 1 from buchung_partner x where x.geschaeftspartner_id = g.id)
               and not exists (select 1 from fixkosten x where x.lieferant_id = g.id)
               and not exists (select 1 from ustid_abfrage x where x.geschaeftspartner_id = g.id)
               and not exists (select 1 from geschaeftspartner_bankverbindung x where x.geschaeftspartner_id = g.id)",
        )
        .bind(&partner)
        .execute(ctx.db())
        .await?;
        sqlx::query("update geschaeftspartner set archiviert_am = $2 where id = any($1) and archiviert_am is null")
            .bind(&partner)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        let vorgaenge: Vec<Uuid> = von(&r.angelegt["vorgaenge"]);
        let offen: Vec<Uuid> = sqlx::query_scalar(
            "select id from vorgang where id = any($1) and zustand not in ('gebucht', 'erledigt_ohne_buchung')",
        )
        .bind(&vorgaenge)
        .fetch_all(ctx.db())
        .await?;
        for v in offen {
            decuma_buchhaltung::eingang::erledigen(ctx, v, "umstieg_zurueckgenommen", None).await?;
        }
        sqlx::query("update umstieg set zustand = 'zurueckgenommen' where id = $1")
            .bind(r.id)
            .execute(ctx.db())
            .await?;
        Ok(Zurueckgenommen {
            umstieg_id: r.id,
            stornos: n,
        })
    }
}

// ---------- DATEV-Format export ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DatevNummernPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// 1001 to 9999999, as the Berater gives it.
    pub beraternummer: u32,
    /// 1 to 99999.
    pub mandantennummer: u32,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DatevNummern {
    pub betrieb_id: Uuid,
    pub beraternummer: u32,
    pub mandantennummer: u32,
}

pub struct DatevNummernSetzen;

impl Command for DatevNummernSetzen {
    const NAME: &'static str = "betrieb.set_datev";
    const DESCRIPTION: &'static str =
        "Set the Beraternummer and Mandantennummer the Berater uses, for the header of the DATEV-Format export.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = DatevNummernPayload;
    type Output = DatevNummern;
    async fn handle(p: DatevNummernPayload, ctx: &mut Ctx) -> Result<DatevNummern, Error> {
        let betrieb = decuma_buchhaltung::betrieb(ctx, p.betrieb_id).await?;
        if !(1001..=9_999_999).contains(&p.beraternummer) || !(1..=99_999).contains(&p.mandantennummer) {
            return Err(validation(
                "Beraternummer 1001 to 9999999, Mandantennummer 1 to 99999",
                "Beraternummer 1001 bis 9999999, Mandantennummer 1 bis 99999.",
            ));
        }
        sqlx::query("update betrieb set datev_beraternummer = $2, datev_mandantennummer = $3 where id = $1")
            .bind(betrieb)
            .bind(p.beraternummer as i32)
            .bind(p.mandantennummer as i32)
            .execute(ctx.db())
            .await?;
        Ok(DatevNummern {
            betrieb_id: betrieb,
            beraternummer: p.beraternummer,
            mandantennummer: p.mandantennummer,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DatevExportPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    /// The mark of the file that its Buchungen are final (header field 21).
    #[serde(default)]
    pub festschreibung: bool,
    /// Whether the opening entries go along; asked when the period holds them.
    #[serde(default)]
    pub eroeffnung: Option<bool>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct DatevExport {
    #[serde(rename = "files")]
    pub dateien: Vec<decuma_commands::export::Datei>,
    pub buchungen: usize,
}

#[derive(sqlx::FromRow)]
struct ExportZeile {
    buchung_id: Uuid,
    nummer: i64,
    datum: NaiveDate,
    text: String,
    storno: bool,
    erfassung: Option<Value>,
    beleg: Option<i64>,
    konto: String,
    seite: String,
    betrag: Betrag,
    steuerschluessel: Option<String>,
    rolle: Option<String>,
}

/// Soll, Haben, gross amount, own Steuerschlüssel.
type Brutto = (String, String, Betrag, Option<String>);

/// The gross lines of one Buchung (kb "Folgen für die Software": a Buchung with several rates or
/// a split becomes several gross lines against its one counter line; the tax lines are not
/// exported). `None` when the Buchung cannot be expressed so.
fn bruttozeilen(z: &[ExportZeile], vortrag: &BTreeSet<String>) -> Option<Vec<Brutto>> {
    let soll = |x: &ExportZeile| x.seite == "soll";
    // An opening Buchung: every Konto against its Vortragskonto, one line each (as datev-stapel-005).
    if let Some(v) = z.iter().find(|x| vortrag.contains(&x.konto)).map(|x| x.konto.clone())
        && z.iter().all(|x| x.steuerschluessel.is_none())
    {
        return Some(
            z.iter()
                .filter(|x| !vortrag.contains(&x.konto))
                .map(|x| {
                    if soll(x) {
                        (x.konto.clone(), v.clone(), x.betrag, None)
                    } else {
                        (v.clone(), x.konto.clone(), x.betrag, None)
                    }
                })
                .collect(),
        );
    }
    // Groups: a base line with its key and the tax lines of that key.
    let basen: Vec<&ExportZeile> = z.iter().filter(|x| x.rolle.as_deref() == Some("basis")).collect();
    let steuer = |x: &ExportZeile| matches!(x.rolle.as_deref(), Some("steuer" | "vorsteuer" | "nicht_abziehbar"));
    let rest: Vec<&ExportZeile> = z
        .iter()
        .filter(|x| x.rolle.as_deref() != Some("basis") && !steuer(x))
        .collect();
    let mut out = vec![];
    if basen.is_empty() {
        let s: Vec<&&ExportZeile> = rest.iter().filter(|x| soll(x)).collect();
        let h: Vec<&&ExportZeile> = rest.iter().filter(|x| !soll(x)).collect();
        match (s.as_slice(), h.as_slice()) {
            ([a], many) => many
                .iter()
                .for_each(|b| out.push((a.konto.clone(), b.konto.clone(), b.betrag, None))),
            (many, [b]) => many
                .iter()
                .for_each(|a| out.push((a.konto.clone(), b.konto.clone(), a.betrag, None))),
            _ => return None,
        }
        return Some(out);
    }
    let [gegen] = rest.as_slice() else { return None };
    let mut summe = Betrag::ZERO;
    for b in &basen {
        if soll(b) == soll(gegen) {
            return None;
        }
        let key = b.steuerschluessel.clone();
        let mut brutto = b.betrag;
        for t in z.iter().filter(|x| steuer(x) && x.steuerschluessel == key) {
            if t.rolle.as_deref() == Some("nicht_abziehbar") {
                return None;
            }
            brutto += if soll(t) == soll(b) { t.betrag } else { -t.betrag };
        }
        summe += brutto;
        let (s, h) = if soll(b) {
            (b.konto.clone(), gegen.konto.clone())
        } else {
            (gegen.konto.clone(), b.konto.clone())
        };
        out.push((s, h, brutto, key));
    }
    (summe == gegen.betrag).then_some(out)
}

pub struct DatevExportieren;

impl Command for DatevExportieren {
    const NAME: &'static str = "datev.export";
    const NUR_LESEND: bool = true;
    const DESCRIPTION: &'static str = "Export the Journal of a period as DATEV-Format Buchungsstapel (one per Wirtschaftsjahr, version 13, Windows-1252): gross lines with the BU-Schlüssel of the Mandant's mapping, a Storno as Generalumkehr. A Buchung the format cannot express fails the export and is named. Without the right \"Sieht Lohn\" a period with payroll is refused (never a partial stack). An unchanged period exports to identical bytes.";
    type Payload = DatevExportPayload;
    type Output = DatevExport;
    async fn replayed(out: Value, ctx: &mut Ctx) -> Result<Value, Error> {
        decuma_mandant::richtlinie::export_wiederholt(ctx, out).await
    }
    async fn handle(p: DatevExportPayload, ctx: &mut Ctx) -> Result<DatevExport, Error> {
        let betrieb = decuma_buchhaltung::betrieb(ctx, p.betrieb_id).await?;
        if p.von > p.bis {
            return Err(validation("von lies after bis", "Der Beginn liegt nach dem Ende."));
        }
        decuma_mandant::richtlinie::export_ohne_lohn_pruefen(ctx, betrieb, p.von, p.bis).await?;
        let (berater, mandant): (Option<i32>, Option<i32>) =
            sqlx::query_as("select datev_beraternummer, datev_mandantennummer from betrieb where id = $1")
                .bind(betrieb)
                .fetch_one(ctx.db())
                .await?;
        let plan = journal::plan(ctx, betrieb, p.von, true).await?;
        let (zu, _, _, _, _) = zuordnung(ctx, betrieb, &plan, p.von).await?;
        let rows: Vec<ExportZeile> = sqlx::query_as(
            "select b.id as buchung_id, b.nummer, b.datum, b.text, (exists(select 1 from buchung_generalumkehr g where g.buchung_id = b.id)
                     or (b.storno_von is not null and not exists(select 1 from buchung_generalumkehr g where g.buchung_id = b.storno_von))) as storno, b.erfassung,
                    (select min(x.nummer) from buchung_beleg bb join beleg x on x.id = bb.beleg_id where bb.buchung_id = b.id) as beleg,
                    z.konto, z.seite, z.betrag, z.steuerschluessel, z.rolle
             from buchung b join buchungszeile z on z.buchung_id = b.id
             where b.betrieb_id = $1 and b.datum between $2 and $3
             order by b.datum, b.nummer, z.pos",
        )
        .bind(betrieb)
        .bind(p.von)
        .bind(p.bis)
        .fetch_all(ctx.db())
        .await?;
        let erzeugt: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
            "select max(erstellt_am) from buchung where betrieb_id = $1 and datum between $2 and $3",
        )
        .bind(betrieb)
        .bind(p.von)
        .bind(p.bis)
        .fetch_one(ctx.db())
        .await?;
        let vortrag: BTreeSet<String> = plan
            .konten
            .values()
            .filter(|k| k.art == "vortrag")
            .map(|k| k.nummer.clone())
            .collect();
        let mut saetze = vec![];
        let mut nicht = vec![];
        let mut i = 0;
        let mut anzahl = 0;
        while i < rows.len() {
            let j = rows[i..]
                .iter()
                .position(|r| r.buchung_id != rows[i].buchung_id)
                .map_or(rows.len(), |n| i + n);
            let b = &rows[i..j];
            anzahl += 1;
            let h = &b[0];
            let beleg = h
                .erfassung
                .as_ref()
                .and_then(|e| {
                    e["umstieg"]["herkunft"]["belegfeld1"]
                        .as_str()
                        .or(e["umstieg"]["belegfeld1"].as_str())
                        .map(String::from)
                })
                .filter(|s| !s.is_empty())
                .or_else(|| h.beleg.map(|n| format!("BELEG{n}")))
                .unwrap_or_default();
            // An imported Buchung goes out with the key it came in with (round trip).
            let bu_ein = h
                .erfassung
                .as_ref()
                .and_then(|e| e["umstieg"]["bu"].as_str())
                .filter(|x| !x.is_empty())
                .map(String::from);
            match bruttozeilen(b, &vortrag) {
                Some(v) => {
                    for (soll, haben, betrag, key) in v {
                        saetze.push(datev::Satz {
                            datum: h.datum,
                            betrag,
                            saldenvortrag: vortrag.contains(&soll) || vortrag.contains(&haben),
                            soll,
                            haben,
                            bu: bu_ein.clone().filter(|_| key.is_some()),
                            steuerschluessel: key,
                            belegnummer: beleg.clone(),
                            text: h.text.clone(),
                            generalumkehr: h.storno,
                            bezug: format!("Buchung {}", h.nummer),
                        });
                    }
                }
                None => nicht.push(h.nummer),
            }
            i = j;
        }
        if !nicht.is_empty() {
            let n = nicht.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ");
            return Err(conflict(
                format!(
                    "the DATEV-Format cannot express Buchung {n} (several lines on both sides or a non-deductible tax)"
                ),
                format!(
                    "Das DATEV-Format kann die Buchung {n} nicht ausdrücken (mehrere Zeilen auf beiden Seiten oder nicht abziehbare Steuer)."
                ),
                "Leave the period out, or correct the Buchung by Storno and Buchungen with one counter line.",
                "Lass den Zeitraum weg oder berichtige die Buchung mit Storno und Buchungen mit einer Gegenzeile.",
            ));
        }
        let offene: i64 = sqlx::query_scalar(
            "select count(*) from vorgang where betrieb_id = $1 and zustand in ('neu', 'gelesen', 'vorgeschlagen', 'rueckfrage')",
        )
        .bind(betrieb)
        .fetch_one(ctx.db())
        .await?;
        if offene > 0 {
            ctx.warn(
                "export_has_open_cases",
                &format!("{offene} Vorgänge in the Eingang are not booked yet (inbox.list); the export holds only what is booked."),
                &format!("{offene} Vorgänge im Eingang sind noch nicht gebucht; der Export enthält nur Gebuchtes."),
            );
        }
        let dateien = datev::schreiben(&datev::Ausfuhr {
            stammdaten: datev::Stammdaten {
                beraternummer: berater.map(|x| x as u32),
                mandantennummer: mandant.map(|x| x as u32),
                wirtschaftsjahr_beginn: wj_beginn(p.von),
                sachkontenlaenge: 4,
                kontenrahmen: Some(plan.version.kennung.to_uppercase()),
            },
            von: p.von,
            bis: p.bis,
            bezeichnung: format!("Decuma {} bis {}", p.von.format("%d.%m.%Y"), p.bis.format("%d.%m.%Y")),
            festschreibung: p.festschreibung,
            erzeugt_am: erzeugt.map_or_else(|| p.von.and_hms_opt(0, 0, 0).unwrap_or_default(), |t| t.naive_utc()),
            saetze,
            eroeffnung: p.eroeffnung,
            zuordnung: &zu,
        })?;
        let gekuerzt: Vec<String> = dateien.iter().flat_map(|d| d.gekuerzt.clone()).collect();
        if !gekuerzt.is_empty() {
            ctx.warn(
                "posting_text_truncated",
                &format!("the Buchungstext of {} is cut to 60 characters", gekuerzt.join(", ")),
                &format!(
                    "Der Buchungstext von {} ist auf 60 Zeichen gekürzt.",
                    gekuerzt.join(", ")
                ),
            );
        }
        Ok(DatevExport {
            buchungen: anzahl,
            dateien: dateien
                .into_iter()
                .map(|d| decuma_commands::export::Datei {
                    dateiname: d.name,
                    medientyp: "text/csv".into(),
                    inhalt: base64::engine::general_purpose::STANDARD.encode(&d.bytes),
                })
                .collect(),
        })
    }
}
