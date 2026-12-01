//! Books 3 master data: Geschäftspartner (Kunde, Lieferant or both) with the CSV import and the
//! check of a USt-IdNr. through its port, and Produkte (ADR 0029).

use chrono::{DateTime, Utc};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use decuma_ports::UstIdPruefung;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{betrieb, internal, json, not_found, validation};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PartnerRolle {
    Kunde,
    Lieferant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Sitz {
    Inland,
    Eu,
    Drittland,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kundenart {
    Unternehmer,
    Verbraucher,
    /// A juristische Person that is no business (a public authority, a Verein with only its ideal
    /// purpose): the six-month duty of § 14 Abs. 2 Satz 2 Nr. 2 UStG applies; with a USt-IdNr. of
    /// another EU state the place is that of a business (§ 3a Abs. 2 Satz 3 UStG).
    JuristischePersonOhneUnternehmen,
    /// Nothing states it (a payment platform names only the person): allowed for a Kunde at home on a
    /// small invoice (`unknown_allowed`); every rule that depends on the kind takes the careful side.
    Unbekannt,
}

impl Kundenart {
    /// A recipient of § 14 Abs. 2 Satz 2 Nr. 1 or 2 UStG: a business, or a juristische Person that is
    /// none; one of unknown kind is treated alike.
    pub fn rechnungspflicht(k: Option<Self>) -> bool {
        matches!(
            k,
            Some(Self::Unternehmer | Self::JuristischePersonOhneUnternehmen | Self::Unbekannt)
        )
    }

    /// §§ 286, 288 BGB: a Kunde of unknown kind is dunned like a Verbraucher.
    pub fn as_consumer(k: Option<Self>) -> bool {
        matches!(k, Some(Self::Verbraucher | Self::Unbekannt))
    }
}

/// Whether an invoice may go to a Kunde of unknown kind (kb umsatzsteuer/rechnungsanforderungen-
/// vorsteuer.md, "Kundenart unbekannt auf einer kleinen Inlandsrechnung"; catalog re-ausgang-020):
/// seat and place of supply at home, at most the small-amount limit, no supply whose tax a business
/// customer would owe (§ 13b Abs. 5 UStG) and none that is taxable only by a waiver (§ 9 UStG).
pub fn unknown_allowed(sitz: Sitz, total: Betrag, limit: Betrag, kategorie: &str, property: bool) -> bool {
    sitz == Sitz::Inland
        && total <= limit
        && !property
        && matches!(
            kategorie,
            "erloes_inland_19" | "erloes_inland_7" | "erloes_kleinunternehmer"
        )
}

fn doppelt<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Ok(Some(Option::deserialize(d)?))
}

/// How a Kunde outside the EU showed that it is a business (Abschnitt 3a.2 Abs. 11 UStAE).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProofKind {
    /// A certificate of an authority of its state (Unternehmerbescheinigung).
    AuthorityCertificate,
    /// Other evidence (a registration number, a commercial register extract).
    Other,
}

/// The stored proof of the business status of a Kunde outside the EU: without it a service outside
/// the catalog of § 3a Abs. 4 UStG is treated as one to a non-business.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BusinessStatusProof {
    pub kind: ProofKind,
    /// The day of the proof.
    pub date: chrono::NaiveDate,
    /// The Beleg that holds it.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EFormat {
    Zugferd,
    Xrechnung,
    Pdf,
}

// Internal: § 8 Abs. 3 Satz 2 KStG, R 8.5 KStR 2022; kb jahresabschluss/koerperschaftsteuer-erklaerung.md
/// How a Geschäftspartner stands to the Mandant, for the flag of a verdeckte Gewinnausschüttung (§
/// 8 Abs. 3 Satz 2 KStG, R 8.5 KStR 2022): a Buchung with such a partner is a trigger the person
/// looks at, never an amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Beziehung {
    Gesellschafter,
    Geschaeftsfuehrer,
    NahestehendePerson,
    /// Sets the relation back to none (never stored).
    Keine,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeschaeftspartnerEingabe {
    /// Only for business_partner.update.
    #[serde(default)]
    #[serde(rename = "business_partner_id")]
    pub geschaeftspartner_id: Option<Uuid>,
    #[serde(default)]
    #[serde(rename = "roles")]
    pub rollen: Option<Vec<PartnerRolle>>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    #[serde(rename = "number")]
    pub nummer: Option<String>,
    #[serde(default)]
    #[serde(rename = "street")]
    pub strasse: Option<String>,
    #[serde(default)]
    #[serde(rename = "postal_code")]
    pub plz: Option<String>,
    #[serde(default)]
    #[serde(rename = "city")]
    pub ort: Option<String>,
    /// ISO 3166 alpha-2, default DE.
    #[serde(default)]
    pub land: Option<String>,
    /// Stated, not derived: the product keeps no list of member states. Default inland for DE.
    #[serde(default)]
    pub sitz: Option<Sitz>,
    #[serde(default)]
    #[serde(rename = "email_invoice")]
    pub email_rechnung: Option<String>,
    #[serde(default)]
    pub ust_idnr: Option<String>,
    #[serde(default)]
    pub steuernummer: Option<String>,
    #[serde(default)]
    pub zahlungsziel_tage: Option<i32>,
    /// Kundennummer of the previous program (DATEV field 99); empty removes it.
    #[serde(default)]
    pub customer_number: Option<String>,
    /// Skonto percentage a Kunde may take (DATEV field 111; the format has no Skonto period for
    /// Debitoren); above 0 and below 100.
    #[serde(default)]
    pub cash_discount_percent: Option<Betrag>,
    /// `unternehmer`: receives the service for its business. Outside the EU only with its status
    /// shown (a certificate of an authority of its state, or other evidence; Abschnitt 3a.2 Abs. 11
    /// UStAE); without that it counts as no business.
    #[serde(default)]
    #[serde(rename = "customer_kind", alias = "kundenart")]
    pub kundenart: Option<Kundenart>,
    /// For a Kunde outside the EU stated as `unternehmer`: the proof of its status (null removes it).
    #[serde(default, deserialize_with = "doppelt")]
    pub business_status_proof: Option<Option<BusinessStatusProof>>,
    #[serde(default)]
    pub leitweg_id: Option<String>,
    #[serde(default)]
    #[serde(rename = "e_invoice", alias = "e_rechnung")]
    pub e_rechnung: Option<EFormat>,
    /// Gesellschafter, Geschäftsführer or nahestehende Person of the Mandant.
    #[serde(default)]
    pub beziehung: Option<Beziehung>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct UstIdErgebnis {
    pub ust_idnr: String,
    /// bestaetigt, ungueltig or nicht_moeglich.
    #[serde(rename = "result")]
    pub ergebnis: String,
    #[serde(rename = "checked_at")]
    pub geprueft_am: DateTime<Utc>,
    /// fake (decuma dev), bzst (the official service), nur_formatpruefung (a German number, or no
    /// own German USt-IdNr. to ask with), nicht_verfuegbar (no service in this installation).
    pub quelle: String,
    pub folge: Option<String>,
    /// The offline format check against the table per member state (no check digit exists).
    #[serde(default)]
    #[serde(rename = "format_valid", alias = "format_gueltig")]
    pub format_gueltig: Option<bool>,
    /// einfach, qualifiziert or format.
    #[serde(default)]
    #[serde(rename = "kind")]
    pub art: Option<String>,
    /// The service's status code (evatr-0000 ...) and its record id.
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
    /// Qualified query: per field (firmenname, strasse, plz, ort) A matches, B differs, C not
    /// asked, D not given by the member state.
    #[serde(default)]
    pub abgleich: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Geschaeftspartner {
    #[serde(rename = "business_partner_id")]
    pub geschaeftspartner_id: Uuid,
    #[serde(rename = "roles")]
    pub rollen: Vec<PartnerRolle>,
    pub name: String,
    #[serde(rename = "number")]
    pub nummer: Option<String>,
    #[serde(rename = "street")]
    pub strasse: Option<String>,
    #[serde(rename = "postal_code")]
    pub plz: Option<String>,
    #[serde(rename = "city")]
    pub ort: Option<String>,
    pub land: String,
    pub sitz: Sitz,
    #[serde(rename = "email_invoice")]
    pub email_rechnung: Option<String>,
    pub ust_idnr: Option<String>,
    pub steuernummer: Option<String>,
    pub zahlungsziel_tage: Option<i32>,
    #[serde(default, rename = "customer_number")]
    pub kundennummer: Option<String>,
    #[serde(default, rename = "cash_discount_percent")]
    pub skonto_prozent: Option<Betrag>,
    /// Where a payment to or from the partner goes: set only by business_partner.set_bank_details
    /// (administration), never by create, update or import.
    #[serde(default)]
    pub iban: Option<String>,
    #[serde(default)]
    pub bic: Option<String>,
    #[serde(rename = "customer_kind", alias = "kundenart")]
    pub kundenart: Option<Kundenart>,
    #[serde(default)]
    pub business_status_proof: Option<BusinessStatusProof>,
    pub ustid_pruefung: Option<UstIdErgebnis>,
    // Internal: kb e-rechnung-erzeugen, 4.1
    /// BT-10 of an XRechnung for a public buyer.
    #[serde(default)]
    pub leitweg_id: Option<String>,
    /// The e-invoice format the Kunde gets: zugferd, xrechnung or pdf; absent: derived (contract).
    #[serde(default)]
    #[serde(rename = "e_invoice", alias = "e_rechnung")]
    pub e_rechnung: Option<EFormat>,
    /// Gesellschafter, Geschäftsführer or nahestehende Person of the Mandant.
    #[serde(default)]
    pub beziehung: Option<Beziehung>,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    #[serde(rename = "archived_at")]
    pub archiviert_am: Option<DateTime<Utc>>,
}

impl Geschaeftspartner {
    pub fn ist_kunde(&self) -> bool {
        self.rollen.contains(&PartnerRolle::Kunde)
    }
    /// The row of the list: role and archive state as categorical columns.
    fn zeile(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        v["role"] = json!(self.rollen.iter().map(text_von).collect::<Vec<_>>());
        v["archived"] = json!(if self.archiviert_am.is_some() { "ja" } else { "nein" });
        v
    }
}

pub(crate) fn text_von<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

pub(crate) fn aus_text<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, Error> {
    serde_json::from_value(Value::String(s.into())).map_err(internal)
}

const SPALTEN_SQL: &str = "select id, rollen, name, nummer, strasse, plz, ort, land, sitz, email_rechnung, ust_idnr,
  steuernummer, zahlungsziel_tage, kundenart, ustid_pruefung, leitweg_id, e_rechnung, beziehung, erstellt_am, archiviert_am,
  business_status_proof, kundennummer, skonto_prozent, b.iban, b.bic
  from geschaeftspartner left join lateral (select iban, bic from geschaeftspartner_bankverbindung b
    where b.geschaeftspartner_id = geschaeftspartner.id order by nr desc limit 1) b on true";

fn aus_zeile(z: sqlx::postgres::PgRow) -> Result<Geschaeftspartner, Error> {
    use sqlx::Row;
    let rollen: Vec<String> = z.try_get("rollen")?;
    let kundenart: Option<String> = z.try_get("kundenart")?;
    let pruefung: Option<Value> = z.try_get("ustid_pruefung")?;
    Ok(Geschaeftspartner {
        geschaeftspartner_id: z.try_get("id")?,
        rollen: rollen.iter().map(|r| aus_text(r)).collect::<Result<_, _>>()?,
        name: z.try_get("name")?,
        nummer: z.try_get("nummer")?,
        strasse: z.try_get("strasse")?,
        plz: z.try_get("plz")?,
        ort: z.try_get("ort")?,
        land: z.try_get("land")?,
        sitz: aus_text(&z.try_get::<String, _>("sitz")?)?,
        email_rechnung: z.try_get("email_rechnung")?,
        ust_idnr: z.try_get("ust_idnr")?,
        steuernummer: z.try_get("steuernummer")?,
        zahlungsziel_tage: z.try_get("zahlungsziel_tage")?,
        kundennummer: z.try_get("kundennummer")?,
        skonto_prozent: z.try_get("skonto_prozent")?,
        iban: z.try_get("iban")?,
        bic: z.try_get("bic")?,
        kundenart: kundenart.as_deref().map(aus_text).transpose()?,
        ustid_pruefung: pruefung.map(serde_json::from_value).transpose().map_err(internal)?,
        business_status_proof: z
            .try_get::<Option<Value>, _>("business_status_proof")?
            .map(serde_json::from_value)
            .transpose()
            .map_err(internal)?,
        leitweg_id: z.try_get("leitweg_id")?,
        e_rechnung: z
            .try_get::<Option<String>, _>("e_rechnung")?
            .as_deref()
            .map(aus_text)
            .transpose()?,
        beziehung: z
            .try_get::<Option<String>, _>("beziehung")?
            .as_deref()
            .map(aus_text)
            .transpose()?,
        erstellt_am: z.try_get("erstellt_am")?,
        archiviert_am: z.try_get("archiviert_am")?,
    })
}

pub(crate) async fn alle(ctx: &mut Ctx) -> Result<Vec<Geschaeftspartner>, Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("{SPALTEN_SQL} order by name, id")))
        .fetch_all(ctx.db())
        .await?;
    rows.into_iter().map(aus_zeile).collect()
}

pub(crate) async fn einer(ctx: &mut Ctx, id: Uuid) -> Result<Geschaeftspartner, Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{SPALTEN_SQL} where id = $1")))
        .bind(id)
        .fetch_optional(ctx.db())
        .await?;
    aus_zeile(row.ok_or_else(|| not_found("Geschäftspartner", "Diesen Geschäftspartner"))?)
}

fn leer(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Merges the input into a record (new: `alt` None) and checks it.
fn zusammen(
    alt: Option<Geschaeftspartner>,
    e: GeschaeftspartnerEingabe,
    now: DateTime<Utc>,
) -> Result<Geschaeftspartner, Error> {
    let neu = alt.is_none();
    let mut g = alt.unwrap_or(Geschaeftspartner {
        geschaeftspartner_id: Uuid::new_v4(),
        rollen: vec![],
        name: String::new(),
        nummer: None,
        strasse: None,
        plz: None,
        ort: None,
        land: "DE".into(),
        sitz: Sitz::Inland,
        email_rechnung: None,
        ust_idnr: None,
        steuernummer: None,
        zahlungsziel_tage: None,
        kundennummer: None,
        skonto_prozent: None,
        iban: None,
        bic: None,
        kundenart: None,
        business_status_proof: None,
        ustid_pruefung: None,
        leitweg_id: None,
        e_rechnung: None,
        beziehung: None,
        erstellt_am: now,
        archiviert_am: None,
    });
    if let Some(r) = e.rollen {
        g.rollen = r;
        g.rollen.dedup();
    }
    if let Some(n) = leer(e.name) {
        g.name = n;
    }
    macro_rules! opt {
        ($($f:ident),*) => {$(if e.$f.is_some() { g.$f = leer(e.$f); })*};
    }
    opt!(nummer, strasse, plz, ort, email_rechnung, steuernummer, leitweg_id);
    if e.e_rechnung.is_some() {
        g.e_rechnung = e.e_rechnung;
    }
    if let Some(b) = e.beziehung {
        g.beziehung = Some(b).filter(|b| *b != Beziehung::Keine);
    }
    if e.ust_idnr.is_some() {
        let n = leer(e.ust_idnr).map(|s| s.replace(' ', "").to_uppercase());
        if n != g.ust_idnr {
            g.ustid_pruefung = None;
        }
        g.ust_idnr = n;
    }
    if e.zahlungsziel_tage.is_some() {
        g.zahlungsziel_tage = e.zahlungsziel_tage;
    }
    if e.customer_number.is_some() {
        g.kundennummer = leer(e.customer_number);
    }
    if let Some(p) = e.cash_discount_percent {
        if p <= Betrag::ZERO || p >= Betrag::from(100) {
            return Err(validation(
                "cash_discount_percent is above 0 and below 100",
                "Der Skonto-Prozentsatz liegt über 0 und unter 100.",
            ));
        }
        g.skonto_prozent = Some(p);
    }
    if e.kundenart.is_some() {
        g.kundenart = e.kundenart;
    }
    if let Some(n) = e.business_status_proof {
        g.business_status_proof = n;
    }
    let land_neu = leer(e.land).map(|l| l.to_uppercase());
    if let Some(l) = &land_neu {
        g.land = l.clone();
    }
    match e.sitz {
        Some(s) => g.sitz = s,
        None if land_neu.is_some() || neu => {
            if g.land == "DE" {
                g.sitz = Sitz::Inland;
            } else {
                return Err(validation(
                    format!("say where {} has its seat: sitz eu or drittland", g.land),
                    format!("Gib an, wo der Sitz liegt ({}): sitz eu oder drittland.", g.land),
                )
                .next("Set sitz to eu or drittland.")
                .next_de("Setze sitz auf eu oder drittland."));
            }
        }
        None => {}
    }
    if g.rollen.is_empty() {
        return Err(validation(
            "a Geschäftspartner is a Kunde, a Lieferant or both",
            "Ein Geschäftspartner ist Kunde, Lieferant oder beides.",
        ));
    }
    if g.name.is_empty() {
        return Err(validation("the name is missing", "Der Name fehlt."));
    }
    if g.land.len() != 2 || !g.land.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err(validation(
            "land is a two-letter country code (ISO 3166)",
            "land ist ein Ländercode aus zwei Buchstaben (ISO 3166).",
        ));
    }
    if g.ist_kunde() && g.kundenart.is_none() {
        return Err(validation(
            "say whether the Kunde is a business or a consumer (kundenart)",
            "Gib an, ob der Kunde Unternehmer oder Verbraucher ist (kundenart).",
        )
        .next("Set kundenart to unternehmer or verbraucher; for a Kunde at home whose kind nothing states, unbekannt (invoices up to 250 euro).")
        .next_de("Setze kundenart auf unternehmer oder verbraucher; für einen Kunden im Inland, dessen Art nirgends steht, auf unbekannt (Rechnungen bis 250 Euro)."));
    }
    if g.kundenart == Some(Kundenart::Unbekannt) && g.sitz != Sitz::Inland {
        return Err(validation(
            "the kind of a Kunde may stay unknown only with a seat at home: abroad it decides the place of the supply",
            "Die Kundenart darf nur bei einem Kunden im Inland offen bleiben: Im Ausland bestimmt sie den Leistungsort.",
        )
        .next("Set kundenart to unternehmer or verbraucher.")
        .next_de("Setze kundenart auf unternehmer oder verbraucher."));
    }
    Ok(g)
}

async fn speichern(ctx: &mut Ctx, g: &Geschaeftspartner) -> Result<(), Error> {
    let rollen: Vec<String> = g.rollen.iter().map(text_von).collect();
    sqlx::query(
        "insert into geschaeftspartner (mandant_id, id, rollen, name, nummer, strasse, plz, ort, land, sitz,
           email_rechnung, ust_idnr, steuernummer, zahlungsziel_tage, kundenart, ustid_pruefung, erstellt_am, archiviert_am,
           leitweg_id, e_rechnung, beziehung, business_status_proof, kundennummer, skonto_prozent)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24)
         on conflict (id) do update set rollen = $3, name = $4, nummer = $5, strasse = $6, plz = $7, ort = $8,
           land = $9, sitz = $10, email_rechnung = $11, ust_idnr = $12, steuernummer = $13, zahlungsziel_tage = $14,
           kundenart = $15, ustid_pruefung = $16, archiviert_am = $18, leitweg_id = $19, e_rechnung = $20, beziehung = $21,
           business_status_proof = $22, kundennummer = $23, skonto_prozent = $24",
    )
    .bind(ctx.target.id())
    .bind(g.geschaeftspartner_id)
    .bind(&rollen)
    .bind(&g.name)
    .bind(&g.nummer)
    .bind(&g.strasse)
    .bind(&g.plz)
    .bind(&g.ort)
    .bind(&g.land)
    .bind(text_von(&g.sitz))
    .bind(&g.email_rechnung)
    .bind(&g.ust_idnr)
    .bind(&g.steuernummer)
    .bind(g.zahlungsziel_tage)
    .bind(g.kundenart.as_ref().map(text_von))
    .bind(g.ustid_pruefung.as_ref().map(json).transpose()?)
    .bind(g.erstellt_am)
    .bind(g.archiviert_am)
    .bind(&g.leitweg_id)
    .bind(g.e_rechnung.as_ref().map(text_von))
    .bind(g.beziehung.as_ref().map(text_von))
    .bind(g.business_status_proof.as_ref().map(json).transpose()?)
    .bind(&g.kundennummer)
    .bind(g.skonto_prozent)
    .execute(ctx.db())
    .await?;
    Ok(())
}

pub const FOLGE_EN: &str = "Without a confirmation by the Bundeszentralamt für Steuern (§ 18e UStG) you may not rely on the USt-IdNr. for a turnover without German tax (Abschnitt 3a.2 Abs. 9 UStAE); confirm it before the first Rechnung.";
pub const FOLGE_DE: &str = "Ohne Bestätigung durch das Bundeszentralamt für Steuern (§ 18e UStG) darfst du dich für einen Umsatz ohne deutsche Steuer nicht auf die USt-IdNr. verlassen (Abschnitt 3a.2 Abs. 9 UStAE); lass sie vor der ersten Rechnung bestätigen.";

/// The USt-IdNr. as typed, normalised (kb ust-idnr-pruefung.md, "Folgen für die Software"):
/// upper case, without blanks and separators.
pub fn normalisieren(n: &str) -> String {
    n.chars()
        .filter(|c| !matches!(c, ' ' | '.' | '-' | '/' | '\t'))
        .collect::<String>()
        .to_uppercase()
}

/// The offline format check: the country code among the 28 of the table, the rest one of its
/// formats (9 digit, N digit 1 to 9, L letter, X letter or digit, S letter, digit, + or *).
pub fn format_gueltig(n: &str, formate: &[(String, Vec<String>)]) -> bool {
    let n = normalisieren(n);
    let Some((_, fs)) = formate.iter().find(|(land, _)| n.starts_with(land.as_str())) else {
        return false;
    };
    let rest: Vec<char> = n[2..].chars().collect();
    fs.iter().any(|f| {
        f.chars().count() == rest.len()
            && f.chars().zip(&rest).all(|(m, c)| match m {
                '9' => c.is_ascii_digit(),
                'N' => matches!(c, '1'..='9'),
                'L' => c.is_ascii_uppercase(),
                'X' => c.is_ascii_uppercase() || c.is_ascii_digit(),
                'S' => c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '+' | '*'),
                m => m == *c,
            })
    })
}

/// The answer of the service by its `status`, never by the HTTP code (kb, "Folgen für die
/// Software"): evatr-0000 and evatr-2008 confirmed, evatr-2001, 2002 and 2006 invalid, anything
/// else not checked. With the comparison of a qualified query.
pub fn auswerten(antwort: &Value) -> (&'static str, Option<String>, std::collections::BTreeMap<String, String>) {
    let status = antwort["status"].as_str().map(String::from);
    let ergebnis = match status.as_deref() {
        Some("evatr-0000" | "evatr-2008") => "bestaetigt",
        Some("evatr-2001" | "evatr-2002" | "evatr-2006") => "ungueltig",
        _ => "nicht_moeglich",
    };
    let abgleich = [
        ("firmenname", "ergFirmenname"),
        ("strasse", "ergStrasse"),
        ("plz", "ergPlz"),
        ("ort", "ergOrt"),
    ]
    .iter()
    .filter_map(|(f, k)| antwort[*k].as_str().map(|v| (f.to_string(), v.to_string())))
    .collect();
    (ergebnis, status, abgleich)
}

/// The meaning of a status that is no confirmation (statusmeldungen of the BZSt, kb
/// ust-idnr-pruefung.md, "Bestätigungsverfahren des BZSt"), for the warning: the number is not
/// valid, and since when or until when.
pub fn statustext(antwort: &Value, sp: decuma_commands::Sprache) -> Option<String> {
    use decuma_commands::Sprache::{De, En};
    let tag = |k: &str| {
        antwort[k]
            .as_str()
            .and_then(|s| s.get(..10)?.parse::<chrono::NaiveDate>().ok())
            .map(|d| sp.tag(d))
    };
    Some(match (antwort["status"].as_str()?, sp) {
        ("evatr-2001", _) => sp
            .pick("The number is not issued.", "Die Nummer ist nicht vergeben.")
            .into(),
        ("evatr-2002", De) => match tag("gueltigAb") {
            Some(a) => format!("Die Nummer ist erst ab dem {a} gültig."),
            None => "Die Nummer ist noch nicht gültig.".into(),
        },
        ("evatr-2002", En) => match tag("gueltigAb") {
            Some(a) => format!("The number is valid only from {a}."),
            None => "The number is not valid yet.".into(),
        },
        ("evatr-2006", De) => match (tag("gueltigAb"), tag("gueltigBis")) {
            (Some(a), Some(b)) => format!("Die Nummer war vom {a} bis zum {b} gültig."),
            _ => "Die Nummer ist nicht mehr gültig.".into(),
        },
        ("evatr-2006", En) => match (tag("gueltigAb"), tag("gueltigBis")) {
            (Some(a), Some(b)) => format!("The number was valid from {a} to {b}."),
            _ => "The number is no longer valid.".into(),
        },
        _ => return None,
    })
}

/// A confirmation from the day of the service or before it (Abschnitt 6a.8 Abs. 6 Satz 1 UStAE: a
/// later one does not show the care at the time of the turnover).
pub fn rechtzeitig(bestaetigt_am: Option<chrono::NaiveDate>, leistung: chrono::NaiveDate) -> bool {
    bestaetigt_am.is_some_and(|d| d <= leistung)
}

const STATUS_DE: &str = "Die Bestätigung des BZSt weicht ab";

/// What was asked and answered, for the record of the query.
pub(crate) struct Protokoll {
    anfrage: Value,
    antwort: Option<Value>,
}

pub(crate) async fn ustid_formate(ctx: &mut Ctx) -> Result<Vec<(String, Vec<String>)>, Error> {
    #[derive(Deserialize)]
    struct E {
        schluessel: String,
        formate: Vec<String>,
    }
    let v = crate::regeln::version(ctx, "ustid", "format", ctx.heute()).await?;
    let e: Vec<E> = v.eintraege()?;
    Ok(e.into_iter().map(|x| (x.schluessel, x.formate)).collect())
}

/// Checks a USt-IdNr.: the format offline, then for a foreign number the qualified confirmation of
/// the BZSt through its port with the Mandant's own German USt-IdNr. (§ 18e Nr. 1 UStG). Never
/// refuses for the answer: unreachable is a result with its consequence (kb: warning, no block).
pub(crate) async fn pruefen(
    ctx: &mut Ctx,
    nummer: &str,
    g: Option<&Geschaeftspartner>,
) -> Result<(UstIdErgebnis, Protokoll), Error> {
    let nummer = normalisieren(nummer);
    let formate = ustid_formate(ctx).await?;
    let format_ok = format_gueltig(&nummer, &formate);
    let eigene: Option<String> = sqlx::query_scalar("select ust_idnr from mandant where mandant_id = $1")
        .bind(ctx.target.id())
        .fetch_one(ctx.db())
        .await?;
    let eigene = eigene.map(|e| normalisieren(&e)).filter(|e| e.starts_with("DE"));
    let anfrage = decuma_ports::Bestaetigungsanfrage {
        anfragende_ustid: eigene.clone().unwrap_or_default(),
        angefragte_ustid: nummer.clone(),
        firmenname: g.map(|g| g.name.clone()),
        ort: g.and_then(|g| g.ort.clone()),
        plz: g.and_then(|g| g.plz.clone()),
        strasse: g.and_then(|g| g.strasse.clone()),
    };
    let qualifiziert = anfrage.firmenname.is_some() && anfrage.ort.is_some();
    let port = ctx.services.get::<UstIdPruefung>().ok();
    let (quelle, antwort) = match (&eigene, nummer.starts_with("DE"), port) {
        // German numbers are confirmed to platform operators only (§ 18e Nr. 3 UStG, evatr-0006).
        (_, true, _) | (None, _, _) => ("nur_formatpruefung", None),
        (Some(_), false, None) => ("nicht_verfuegbar", None),
        (Some(_), false, Some(p)) => (p.1, Some(p.0.abfragen(&anfrage).await)),
    };
    let (ergebnis, status, abgleich) = match &antwort {
        Some(Ok(v)) => auswerten(v),
        _ => ("nicht_moeglich", None, Default::default()),
    };
    let en = ctx.sprache == decuma_commands::Sprache::En;
    let mut folge = vec![];
    if !format_ok {
        folge.push(if en {
            "The number does not have the format of its member state; ask the Kunde for the right one.".to_string()
        } else {
            "Die Nummer hat nicht das Format ihres Mitgliedstaats; frag den Kunden nach der richtigen.".to_string()
        });
    }
    match (ergebnis, quelle) {
        ("bestaetigt", _) if status.as_deref() == Some("evatr-2008") => folge.push(
            ctx.sprache
                .pick(
                    "Valid; the BZSt reports a special case for the qualified confirmation: ask the BZSt.",
                    "Gültig; das BZSt meldet bei der qualifizierten Bestätigung eine Besonderheit: frag beim BZSt nach.",
                )
                .to_string(),
        ),
        ("bestaetigt", _) => {}
        (_, "nur_formatpruefung") if nummer.starts_with("DE") => folge.push(if en {
            "A German USt-IdNr. is checked for its format only; the BZSt confirms it to platform operators only (§ 18e Nr. 3 UStG).".into()
        } else {
            "Eine deutsche USt-IdNr. wird nur auf ihr Format geprüft; das BZSt bestätigt sie nur Betreibern elektronischer Schnittstellen (§ 18e Nr. 3 UStG).".into()
        }),
        (_, "nur_formatpruefung") => folge.push(if en {
            "Only the format was checked: the confirmation needs your own German USt-IdNr. (Konto > Unternehmen).".into()
        } else {
            "Nur das Format wurde geprüft: die Bestätigung braucht deine eigene deutsche USt-IdNr. (Konto > Unternehmen).".into()
        }),
        ("ungueltig", _) => folge.push(format!(
            "{} {}{}",
            ctx.sprache.pick("The BZSt does not confirm the number.", "Das BZSt bestätigt die Nummer nicht."),
            match &antwort {
                Some(Ok(v)) => statustext(v, ctx.sprache).map(|t| t + " ").unwrap_or_default(),
                _ => String::new(),
            },
            ctx.sprache.pick(FOLGE_EN, FOLGE_DE)
        )),
        _ => folge.push(format!(
            "{} {}",
            ctx.sprache.pick(
                "The confirmation was not possible now; repeat it later (not at once).",
                "Die Bestätigung war gerade nicht möglich; wiederhole sie später (nicht sofort)."
            ),
            ctx.sprache.pick(FOLGE_EN, FOLGE_DE)
        )),
    }
    let abweichend: Vec<&String> = abgleich
        .iter()
        .filter(|(_, v)| v.as_str() == "B")
        .map(|(k, _)| k)
        .collect();
    if ergebnis == "bestaetigt" && !abweichend.is_empty() {
        let f = abweichend.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
        folge.push(if en {
            format!("The BZSt reports a difference in: {f}; ask the Kunde for the registered data.")
        } else {
            format!("{STATUS_DE} bei: {f}; frag den Kunden nach den eingetragenen Daten.")
        });
    }
    let e = UstIdErgebnis {
        ust_idnr: nummer.clone(),
        ergebnis: ergebnis.into(),
        geprueft_am: ctx.now,
        quelle: quelle.into(),
        folge: (!folge.is_empty()).then(|| folge.join(" ")),
        format_gueltig: Some(format_ok),
        art: Some(
            if antwort.is_none() {
                "format"
            } else if qualifiziert {
                "qualifiziert"
            } else {
                "einfach"
            }
            .into(),
        ),
        status,
        id: match &antwort {
            Some(Ok(v)) => v["id"].as_str().map(String::from),
            _ => None,
        },
        abgleich,
    };
    let p = Protokoll {
        anfrage: serde_json::to_value(&anfrage).map_err(internal)?,
        antwort: match antwort {
            Some(Ok(v)) => Some(v),
            Some(Err(x)) => Some(json!({ "fehler": x })),
            None => None,
        },
    };
    Ok((e, p))
}

/// The record of a query: kept unchanged, a new query is a new row (Abschnitt 18e.1 Abs. 2 UStAE).
pub(crate) async fn protokollieren(
    ctx: &mut Ctx,
    partner: Option<Uuid>,
    e: &UstIdErgebnis,
    p: Protokoll,
) -> Result<(), Error> {
    sqlx::query(
        "insert into ustid_abfrage (mandant_id, id, geschaeftspartner_id, ust_idnr, art, anfrage, antwort, status, ergebnis, quelle, angefragt_am)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(partner)
    .bind(&e.ust_idnr)
    .bind(e.art.as_deref().unwrap_or("format"))
    .bind(p.anfrage)
    .bind(p.antwort)
    .bind(&e.status)
    .bind(&e.ergebnis)
    .bind(&e.quelle)
    .bind(e.geprueft_am)
    .execute(ctx.db())
    .await?;
    Ok(())
}

pub(crate) fn warnen_format(ctx: &mut Ctx, g: &Geschaeftspartner) {
    if g.ustid_pruefung.as_ref().and_then(|p| p.format_gueltig) == Some(false) {
        let n = g.ust_idnr.clone().unwrap_or_default();
        ctx.warn(
            "ust_idnr_format",
            &format!("USt-IdNr. {n} does not have the format of its member state."),
            &format!("Die USt-IdNr. {n} hat nicht das Format ihres Mitgliedstaats."),
        );
    }
}

/// At issuing: a confirmation must exist from before the day of the service (kb
/// ust-idnr-pruefung.md, "Folgen für die Software"); else the warning, never a refusal.
pub(crate) fn warnen_ustid_am(ctx: &mut Ctx, g: &Geschaeftspartner, leistung: chrono::NaiveDate) {
    let am = g
        .ustid_pruefung
        .as_ref()
        .filter(|p| p.ergebnis == "bestaetigt")
        .map(|p| ctx.zeitzone().tag(p.geprueft_am));
    if g.ust_idnr.is_some() && !rechtzeitig(am, leistung) {
        let n = g.ust_idnr.clone().unwrap_or_default();
        ctx.warn(
            "ust_idnr_not_confirmed",
            &format!(
                "USt-IdNr. {n} of {} has no confirmation from before the service. {FOLGE_EN}",
                g.name
            ),
            &format!(
                "Für die USt-IdNr. {n} von {} liegt keine Bestätigung von vor der Leistung vor. {FOLGE_DE}",
                g.name
            ),
        );
    }
}

pub(crate) fn warnen_ustid(ctx: &mut Ctx, g: &Geschaeftspartner) {
    if g.ust_idnr.is_some() && g.ustid_pruefung.as_ref().is_none_or(|p| p.ergebnis != "bestaetigt") {
        let n = g.ust_idnr.clone().unwrap_or_default();
        ctx.warn(
            "ust_idnr_not_confirmed",
            &format!("USt-IdNr. {n} of {} is not confirmed. {FOLGE_EN}", g.name),
            &format!("Die USt-IdNr. {n} von {} ist nicht bestätigt. {FOLGE_DE}", g.name),
        );
    }
}

pub struct Anlegen;

impl Command for Anlegen {
    const NAME: &'static str = "business_partner.create";
    const DESCRIPTION: &'static str = "Create a Geschäftspartner: a Kunde, a Lieferant or both, with address, country and seat, e-mail for invoices, USt-IdNr., Steuernummer, payment term and, for a Kunde, business or consumer.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = GeschaeftspartnerEingabe;
    type Output = Geschaeftspartner;
    async fn handle(mut e: GeschaeftspartnerEingabe, ctx: &mut Ctx) -> Result<Geschaeftspartner, Error> {
        betrieb(ctx, None).await?;
        e.geschaeftspartner_id = None;
        let mut g = zusammen(None, e, ctx.now)?;
        // The format at once; § 18e UStG confirms foreign numbers: asked at once.
        let mut protokoll = None;
        if let Some(n) = g.ust_idnr.clone() {
            let (e, p) = pruefen(ctx, &n, Some(&g)).await?;
            g.ustid_pruefung = Some(e);
            protokoll = Some(p);
        }
        speichern(ctx, &g).await?;
        if let (Some(p), Some(e)) = (protokoll, &g.ustid_pruefung) {
            protokollieren(ctx, Some(g.geschaeftspartner_id), e, p).await?;
        }
        warnen_format(ctx, &g);
        if g.sitz == Sitz::Eu {
            warnen_ustid(ctx, &g);
        }
        Ok(g)
    }
}

pub struct Aendern;

impl Command for Aendern {
    const NAME: &'static str = "business_partner.update";
    const DESCRIPTION: &'static str = "Change a Geschäftspartner (geschaeftspartner_id and only the fields sent). An issued Rechnung keeps the data it was issued with.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = GeschaeftspartnerEingabe;
    type Output = Geschaeftspartner;
    async fn handle(e: GeschaeftspartnerEingabe, ctx: &mut Ctx) -> Result<Geschaeftspartner, Error> {
        let id = e
            .geschaeftspartner_id
            .ok_or_else(|| validation("geschaeftspartner_id is missing", "geschaeftspartner_id fehlt."))?;
        let alt = einer(ctx, id).await?;
        if alt.archiviert_am.is_some() {
            return Err(Error::new(Code::Conflict, "this Geschäftspartner is archived")
                .de("Dieser Geschäftspartner ist archiviert."));
        }
        let mut g = zusammen(Some(alt), e, ctx.now)?;
        let mut protokoll = None;
        if let Some(n) = g.ust_idnr.clone()
            && g.ustid_pruefung.is_none()
        {
            let (e, p) = pruefen(ctx, &n, Some(&g)).await?;
            g.ustid_pruefung = Some(e);
            protokoll = Some(p);
        }
        speichern(ctx, &g).await?;
        if let (Some(p), Some(e)) = (protokoll, &g.ustid_pruefung) {
            protokollieren(ctx, Some(g.geschaeftspartner_id), e, p).await?;
        }
        warnen_format(ctx, &g);
        if g.sitz == Sitz::Eu {
            warnen_ustid(ctx, &g);
        }
        Ok(g)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartnerId {
    #[serde(rename = "business_partner_id")]
    pub geschaeftspartner_id: Uuid,
}

pub struct Archivieren;

impl Command for Archivieren {
    const NAME: &'static str = "business_partner.archive";
    const DESCRIPTION: &'static str =
        "Archive a Geschäftspartner: no longer offered in the editor; its Rechnungen stay.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = PartnerId;
    type Output = Geschaeftspartner;
    async fn handle(p: PartnerId, ctx: &mut Ctx) -> Result<Geschaeftspartner, Error> {
        let mut g = einer(ctx, p.geschaeftspartner_id).await?;
        g.archiviert_am.get_or_insert(ctx.now);
        speichern(ctx, &g).await?;
        Ok(g)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "PartnerBankDetails")]
pub struct BankdatenPayload {
    pub business_partner_id: Uuid,
    /// The partner's account; null removes it.
    pub iban: Option<String>,
    #[serde(default)]
    pub bic: Option<String>,
}

/// Where a payment goes (ADR 0052, #224): administration, apart from the master data a bookkeeping
/// key may change, and only with a Begründung (the call's rationale), which the Command-Log keeps
/// with the Actor. Insert-only rows: the newest holds.
pub struct BankdatenSetzen;

impl Command for BankdatenSetzen {
    const NAME: &'static str = "business_partner.set_bank_details";
    const DESCRIPTION: &'static str = "Set or remove the bank account (IBAN, BIC) of a Geschäftspartner; needs a rationale. The previous account stays in the history.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Administration);
    type Payload = BankdatenPayload;
    type Output = Geschaeftspartner;
    async fn handle(p: BankdatenPayload, ctx: &mut Ctx) -> Result<Geschaeftspartner, Error> {
        if ctx.begruendung().is_none_or(|b| b.trim().is_empty()) {
            return Err(validation(
                "a change of the bank account needs a rationale",
                "Eine Änderung der Bankverbindung braucht eine Begründung.",
            )
            .next("Give the reason as the call's rationale, for example the partner's letter with the new account.")
            .next_de("Gib die Begründung an, etwa das Schreiben des Partners mit der neuen Bankverbindung."));
        }
        let g = einer(ctx, p.business_partner_id).await?;
        if g.archiviert_am.is_some() {
            return Err(Error::new(Code::Conflict, "this Geschäftspartner is archived")
                .de("Dieser Geschäftspartner ist archiviert."));
        }
        let iban = leer(p.iban)
            .map(|i| crate::bank::iban_gueltig(&i, "IBAN"))
            .transpose()?;
        let bic = leer(p.bic).map(|b| crate::bank::bic_gueltig(&b)).transpose()?;
        if bic.is_some() && iban.is_none() {
            return Err(validation("a BIC needs an IBAN", "Eine BIC braucht eine IBAN."));
        }
        sqlx::query(
            "insert into geschaeftspartner_bankverbindung (mandant_id, id, geschaeftspartner_id, iban, bic, actor, angelegt_am)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(g.geschaeftspartner_id)
        .bind(&iban)
        .bind(&bic)
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        einer(ctx, g.geschaeftspartner_id).await
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PartnerBuchung {
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "date")]
    pub datum: chrono::NaiveDate,
    pub text: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PartnerAkte {
    #[serde(flatten)]
    pub partner: Geschaeftspartner,
    #[serde(rename = "invoices")]
    pub rechnungen: Vec<crate::rechnung::Rechnungszeile>,
    pub offene_posten: Vec<crate::zahlung::OffenerPosten>,
    pub buchungen: Vec<PartnerBuchung>,
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "business_partner.get";
    const DESCRIPTION: &'static str = "One Geschäftspartner with its Rechnungen, Offene Posten and Buchungen.";
    const KIND: Kind = Kind::Query;
    type Payload = PartnerId;
    type Output = PartnerAkte;
    async fn handle(p: PartnerId, ctx: &mut Ctx) -> Result<PartnerAkte, Error> {
        let partner = einer(ctx, p.geschaeftspartner_id).await?;
        let rechnungen: Vec<_> = crate::rechnung::zeilen(ctx)
            .await?
            .into_iter()
            .filter(|r| r.kunde_id == partner.geschaeftspartner_id)
            .collect();
        let verborgen: Vec<Uuid> = decuma_mandant::richtlinie::lohn_verborgen(ctx)
            .await?
            .into_keys()
            .collect();
        let rows: Vec<(Uuid, i64, chrono::NaiveDate, String, Betrag)> = sqlx::query_as(
            "select b.id, b.nummer, b.datum, b.text,
               coalesce((select sum(betrag) from buchungszeile z where z.buchung_id = b.id and z.seite = 'soll'), 0)
             from buchung b where b.id in (select buchung_id from buchung_partner where geschaeftspartner_id = $1
               union select buchung_id from rechnung where kunde_id = $1 and buchung_id is not null)
               and not b.id = any($2)
             order by b.nummer",
        )
        .bind(partner.geschaeftspartner_id)
        .bind(&verborgen)
        .fetch_all(ctx.db())
        .await?;
        let ids: Vec<Uuid> = rows.iter().map(|r| r.0).collect();
        let heute = ctx.heute();
        let offene_posten = crate::zahlung::alle(ctx, heute, None)
            .await?
            .into_iter()
            .filter(|op| ids.contains(&op.buchung_id) && !op.rest.is_zero())
            .collect();
        Ok(PartnerAkte {
            partner,
            rechnungen,
            offene_posten,
            buchungen: rows
                .into_iter()
                .map(|(buchung_id, nummer, datum, text, betrag)| PartnerBuchung {
                    buchung_id,
                    nummer,
                    datum,
                    text,
                    betrag,
                })
                .collect(),
        })
    }
}

const PARTNER: Spalten = Spalten {
    text: &["name", "number", "email_invoice", "ust_idnr"],
    datum: Some("created_at"),
    kategorien: &["role", "sitz", "archived"],
    sortierbar: &["name", "number", "created_at"],
    csv: Some(&[
        "number",
        "name",
        "street",
        "postal_code",
        "city",
        "land",
        "sitz",
        "email_invoice",
        "ust_idnr",
        "steuernummer",
        "zahlungsziel_tage",
        "customer_kind",
    ]),
};

pub struct ListeAbfrage;

impl Command for ListeAbfrage {
    const NAME: &'static str = "business_partner.list";
    const DESCRIPTION: &'static str = "Kunden and Lieferanten (filter rolle) with search, filters, sorting and CSV.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&PARTNER);
    type Payload = Listenabfrage;
    type Output = Liste<Value>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Value>, Error> {
        let zeilen: Vec<Value> = alle(ctx).await?.iter().map(Geschaeftspartner::zeile).collect();
        q.anwenden(zeilen, &PARTNER)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "PartnerPruefenPayload")]
#[serde(deny_unknown_fields)]
pub struct PruefenPayload {
    pub ust_idnr: String,
    #[serde(default)]
    #[serde(rename = "business_partner_id")]
    pub geschaeftspartner_id: Option<Uuid>,
}

pub struct UstIdPruefen;

impl Command for UstIdPruefen {
    const NAME: &'static str = "ust_idnr.check";
    const DESCRIPTION: &'static str = "Ask the official confirmation of a foreign USt-IdNr. (§ 18e UStG) through its port; with geschaeftspartner_id the answer is stored on that record. Never refuses for the answer.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = PruefenPayload;
    type Output = UstIdErgebnis;
    async fn handle(p: PruefenPayload, ctx: &mut Ctx) -> Result<UstIdErgebnis, Error> {
        let n = normalisieren(&p.ust_idnr);
        let g = match p.geschaeftspartner_id {
            Some(id) => Some(einer(ctx, id).await?).filter(|g| g.ust_idnr.as_deref() == Some(n.as_str())),
            None => None,
        };
        let (r, prot) = pruefen(ctx, &n, g.as_ref()).await?;
        protokollieren(ctx, g.as_ref().map(|g| g.geschaeftspartner_id), &r, prot).await?;
        if let Some(mut g) = g {
            g.ustid_pruefung = Some(r.clone());
            speichern(ctx, &g).await?;
        }
        Ok(r)
    }
}

// ---------- CSV import ----------

const FELDER: [&str; 14] = [
    "name",
    "number",
    "street",
    "postal_code",
    "city",
    "land",
    "sitz",
    "email_invoice",
    "ust_idnr",
    "steuernummer",
    "zahlungsziel_tage",
    "kundenart",
    "customer_number",
    "cash_discount_percent",
];

/// The field a column name proposes (lower case, letters and digits only).
fn vorschlag(name: &str) -> &'static str {
    let n: String = name
        .to_lowercase()
        .replace('ä', "ae")
        .replace('ö', "oe")
        .replace('ü', "ue")
        .replace('ß', "ss")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    match n.as_str() {
        "name" | "firma" | "kunde" | "lieferant" | "firmenname" | "kundenname" => "name",
        "nummer" | "kundennummer" | "kundennr" | "nr" | "lieferantennummer" => "number",
        "strasse" | "adresse" | "anschrift" | "strassehausnummer" => "street",
        "plz" | "postleitzahl" => "postal_code",
        "ort" | "stadt" => "city",
        "land" | "laendercode" => "land",
        "sitz" => "sitz",
        "email" | "emailrechnung" | "rechnungsemail" | "mail" => "email_invoice",
        "ustidnr" | "ustid" | "umsatzsteueridentifikationsnummer" | "vatid" => "ust_idnr",
        "steuernummer" | "stnr" => "steuernummer",
        "zahlungsziel" | "zahlungszieltage" => "zahlungsziel_tage",
        "kundenart" => "kundenart",
        _ => "nicht_uebernehmen",
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportPayload {
    /// The CSV file, base64 (not written to the Command-Log).
    #[schemars(extend("contentEncoding" = "base64"))]
    #[serde(rename = "content")]
    pub inhalt: String,
    #[serde(rename = "role")]
    pub rolle: PartnerRolle,
    /// Column name to field or nicht_uebernehmen; absent: proposed from the column names.
    #[serde(default)]
    #[serde(rename = "assignment")]
    pub zuordnung: Option<std::collections::BTreeMap<String, String>>,
    /// For Kunden: the kundenart of every row without a value of its own. Absent: such a row is
    /// an error (no silent default).
    #[serde(default)]
    #[serde(rename = "customer_kind", alias = "kundenart")]
    pub kundenart: Option<Kundenart>,
    #[serde(rename = "preview")]
    pub vorschau: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ImportSpalte {
    #[serde(rename = "column")]
    pub spalte: usize,
    pub name: String,
    #[serde(rename = "first_value")]
    pub erster_wert: String,
    pub feld: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ImportZeile {
    pub zeile: usize,
    pub name: String,
    /// neu, schon_vorhanden or fehler.
    pub status: String,
    #[serde(rename = "error")]
    pub fehler: Option<String>,
    #[serde(rename = "business_partner_id")]
    pub geschaeftspartner_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PartnerImport {
    #[serde(rename = "columns")]
    pub spalten: Vec<ImportSpalte>,
    #[serde(rename = "rows")]
    pub zeilen: Vec<ImportZeile>,
    pub neu: usize,
    pub schon_vorhanden: usize,
    #[serde(rename = "error")]
    pub fehler: usize,
    #[serde(rename = "result")]
    pub ergebnis: String,
}

/// The records of a contacts CSV (Windows-1252 or UTF-8, `;` or `,`), the header first.
pub fn csv_lesen(bytes: &[u8]) -> Vec<Vec<String>> {
    let text = crate::bankformat::latin1_oder_utf8(crate::bankformat::ohne_bom(bytes));
    let kopf = text.lines().next().unwrap_or_default();
    let trenn = if kopf.matches(';').count() >= kopf.matches(',').count() {
        ';'
    } else {
        ','
    };
    crate::bankformat::datensaetze(&text, trenn)
}

pub struct Importieren;

impl Command for Importieren {
    const NAME: &'static str = "business_partner.import";
    const DESCRIPTION: &'static str = "PartnerImport Kunden or Lieferanten from a CSV file (base64): columns mapped to fields (proposed from the names), each row new or existing; with vorschau nothing is written, else the new rows are created and existing records stay unchanged.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const SECRET: &'static [&'static str] = &["content"];
    type Payload = ImportPayload;
    type Output = PartnerImport;
    async fn handle(p: ImportPayload, ctx: &mut Ctx) -> Result<PartnerImport, Error> {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(p.inhalt.as_bytes())
            .map_err(|_| validation("inhalt is not base64", "inhalt ist kein base64."))?;
        let saetze = csv_lesen(&bytes);
        let Some((namen, daten)) = saetze.split_first() else {
            return Err(validation("the file is empty", "Die Datei ist leer."));
        };
        let mut felder: Vec<String> = Vec::new();
        for n in namen {
            let f = match &p.zuordnung {
                Some(z) => z.get(n.trim()).cloned().unwrap_or_else(|| "nicht_uebernehmen".into()),
                None => vorschlag(n).into(),
            };
            if f != "nicht_uebernehmen" && !FELDER.contains(&f.as_str()) {
                return Err(validation(
                    format!("no field {f}; fields: {}", FELDER.join(", ")),
                    format!("Kein Feld {f}; Felder: {}", FELDER.join(", ")),
                ));
            }
            if f != "nicht_uebernehmen" && felder.contains(&f) {
                return Err(validation(
                    format!("the field {f} is mapped twice"),
                    format!("Das Feld {f} ist zweimal zugeordnet."),
                ));
            }
            felder.push(f);
        }
        let spalten = namen
            .iter()
            .enumerate()
            .map(|(i, n)| ImportSpalte {
                spalte: i + 1,
                name: n.trim().into(),
                erster_wert: daten.first().and_then(|d| d.get(i)).cloned().unwrap_or_default(),
                feld: felder[i].clone(),
            })
            .collect();
        let bestand: Vec<Geschaeftspartner> = alle(ctx)
            .await?
            .into_iter()
            .filter(|g| g.rollen.contains(&p.rolle))
            .collect();
        let (mut zeilen, mut neu_n, mut da_n, mut fehler_n) = (vec![], 0, 0, 0);
        let mut gesehen: Vec<Geschaeftspartner> = vec![];
        for (i, d) in daten.iter().enumerate() {
            let mut m = serde_json::Map::new();
            for (k, f) in felder.iter().enumerate() {
                let w = d.get(k).map(|s| s.trim()).unwrap_or_default();
                if f == "nicht_uebernehmen" || w.is_empty() {
                    continue;
                }
                let v = match f.as_str() {
                    "zahlungsziel_tage" => w.parse::<i32>().map(Value::from).unwrap_or(Value::String(w.into())),
                    "sitz" | "kundenart" => Value::String(w.to_lowercase()),
                    _ => Value::String(w.into()),
                };
                m.insert(f.clone(), v);
            }
            let name = m.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            m.insert("roles".into(), json!([p.rolle]));
            if p.rolle == PartnerRolle::Kunde
                && !m.contains_key("kundenart")
                && let Some(k) = p.kundenart
            {
                m.insert("kundenart".into(), json!(k));
            }
            let geprueft = serde_json::from_value::<GeschaeftspartnerEingabe>(Value::Object(m))
                .map_err(|e| e.to_string())
                .and_then(|e| zusammen(None, e, ctx.now).map_err(|e| e.detail(ctx.sprache).to_string()));
            let zeile = i + 2;
            match geprueft {
                Err(f) => {
                    fehler_n += 1;
                    zeilen.push(ImportZeile {
                        zeile,
                        name,
                        status: "fehler".into(),
                        fehler: Some(f),
                        geschaeftspartner_id: None,
                    });
                }
                Ok(g) => {
                    let gleich = |b: &&Geschaeftspartner| {
                        (g.ust_idnr.is_some() && b.ust_idnr == g.ust_idnr)
                            || (g.nummer.is_some() && b.nummer == g.nummer)
                            || b.name.to_lowercase() == g.name.to_lowercase()
                    };
                    if let Some(b) = bestand.iter().chain(gesehen.iter()).find(gleich) {
                        da_n += 1;
                        zeilen.push(ImportZeile {
                            zeile,
                            name: g.name.clone(),
                            status: "schon_vorhanden".into(),
                            fehler: None,
                            geschaeftspartner_id: Some(b.geschaeftspartner_id),
                        });
                    } else {
                        neu_n += 1;
                        if !p.vorschau {
                            speichern(ctx, &g).await?;
                        }
                        zeilen.push(ImportZeile {
                            zeile,
                            name: g.name.clone(),
                            status: "neu".into(),
                            fehler: None,
                            geschaeftspartner_id: (!p.vorschau).then_some(g.geschaeftspartner_id),
                        });
                        gesehen.push(g);
                    }
                }
            }
        }
        if da_n > 0 {
            ctx.warn(
                "customer_already_existing",
                &format!("{da_n} rows exist already; they stay unchanged"),
                &format!("{da_n} Zeilen gibt es schon; sie bleiben unverändert"),
            );
        }
        if p.vorschau {
            zeilen.truncate(20);
        }
        Ok(PartnerImport {
            spalten,
            zeilen,
            neu: neu_n,
            schon_vorhanden: da_n,
            fehler: fehler_n,
            ergebnis: ctx
                .sprache
                .pick(
                    &format!("{neu_n} new, {da_n} existing, {fehler_n} with an error."),
                    &format!("{neu_n} neu, {da_n} schon vorhanden, {fehler_n} mit Fehler."),
                )
                .to_string(),
        })
    }
}

// ---------- Produkte ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProduktArt {
    Leistung,
    Lieferung,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Produkt {
    #[serde(rename = "product_id", alias = "produkt_id")]
    pub produkt_id: Uuid,
    pub name: String,
    #[serde(rename = "unit", alias = "einheit")]
    pub einheit: String,
    #[serde(rename = "net_price", alias = "preis_netto")]
    pub preis_netto: Betrag,
    #[serde(rename = "category")]
    pub kategorie: String,
    pub steuersatz: Option<Betrag>,
    #[serde(rename = "kind")]
    pub art: ProduktArt,
    #[serde(rename = "description")]
    pub beschreibung: Option<String>,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    #[serde(rename = "archived_at")]
    pub archiviert_am: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProduktEingabe {
    /// Only for product.update.
    #[serde(default)]
    #[serde(rename = "product_id", alias = "produkt_id")]
    pub produkt_id: Option<Uuid>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    #[serde(rename = "unit", alias = "einheit")]
    pub einheit: Option<String>,
    #[serde(default)]
    #[serde(rename = "net_price", alias = "preis_netto")]
    pub preis_netto: Option<Betrag>,
    #[serde(default)]
    #[serde(rename = "category")]
    pub kategorie: Option<String>,
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    #[serde(default)]
    #[serde(rename = "kind")]
    pub art: Option<ProduktArt>,
    #[serde(default)]
    #[serde(rename = "description")]
    pub beschreibung: Option<String>,
}

type ProduktZeile = (
    Uuid,
    String,
    String,
    Betrag,
    String,
    Option<Betrag>,
    String,
    Option<String>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

pub(crate) async fn produkte(ctx: &mut Ctx, nur: Option<Uuid>) -> Result<Vec<Produkt>, Error> {
    let rows: Vec<ProduktZeile> = sqlx::query_as(
        "select id, name, einheit, preis_netto, kategorie, steuersatz, art, beschreibung, erstellt_am, archiviert_am
         from produkt where $1::uuid is null or id = $1 order by name, id",
    )
    .bind(nur)
    .fetch_all(ctx.db())
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(Produkt {
                produkt_id: r.0,
                name: r.1,
                einheit: r.2,
                preis_netto: r.3,
                kategorie: r.4,
                steuersatz: r.5,
                art: aus_text(&r.6)?,
                beschreibung: r.7,
                erstellt_am: r.8,
                archiviert_am: r.9,
            })
        })
        .collect()
}

pub(crate) async fn produkt(ctx: &mut Ctx, id: Uuid) -> Result<Produkt, Error> {
    produkte(ctx, Some(id))
        .await?
        .pop()
        .ok_or_else(|| not_found("Produkt", "Dieses Produkt"))
}

async fn produkt_speichern(ctx: &mut Ctx, e: ProduktEingabe) -> Result<Produkt, Error> {
    let alt = match e.produkt_id {
        Some(id) => Some(produkt(ctx, id).await?),
        None => None,
    };
    let mut p = alt.unwrap_or(Produkt {
        produkt_id: Uuid::new_v4(),
        name: String::new(),
        einheit: String::new(),
        preis_netto: Betrag::ZERO,
        kategorie: String::new(),
        steuersatz: None,
        art: ProduktArt::Leistung,
        beschreibung: None,
        erstellt_am: ctx.now,
        archiviert_am: None,
    });
    if let Some(n) = leer(e.name) {
        p.name = n;
    }
    if let Some(n) = leer(e.einheit) {
        p.einheit = n;
    }
    if let Some(x) = e.preis_netto {
        p.preis_netto = x.round_dp(2);
    }
    if let Some(k) = e.kategorie {
        p.kategorie = k;
    }
    if e.steuersatz.is_some() {
        p.steuersatz = e.steuersatz;
    }
    if let Some(a) = e.art {
        p.art = a;
    }
    if e.beschreibung.is_some() {
        p.beschreibung = leer(e.beschreibung);
    }
    if p.name.is_empty() || p.einheit.is_empty() {
        return Err(validation(
            "a Produkt needs a name and a unit",
            "Ein Produkt braucht Namen und Einheit.",
        ));
    }
    let heute = ctx.heute();
    let (_, kategorien) = crate::regeln::kategorien(ctx, heute).await?;
    let einnahmen: Vec<&crate::regeln::KategorieRegel> =
        kategorien.iter().filter(|k| k.richtung == "einnahme").collect();
    let liste = einnahmen
        .iter()
        .map(|k| k.schluessel.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let Some(k) = einnahmen.iter().find(|k| k.schluessel == p.kategorie) else {
        return Err(validation(
            format!("{:?} is no revenue Kategorie valid today; valid: {liste}", p.kategorie),
            format!(
                "{:?} ist heute keine Kategorie für Einnahmen; gültig: {liste}",
                p.kategorie
            ),
        )
        .next("Choose a Kategorie from category.list with richtung einnahme.")
        .next_de("Wähle eine Kategorie für Einnahmen."));
    };
    let saetze = k.steuerschluessel.keys().cloned().collect::<Vec<_>>().join(", ");
    if k.steuerschluessel.len() == 1 {
        p.steuersatz = k.steuerschluessel.keys().next().and_then(|s| s.parse().ok());
    } else if p
        .steuersatz
        .is_none_or(|s| !k.steuerschluessel.contains_key(&crate::regeln::satz_text(Some(s))))
    {
        return Err(validation(
            format!("Kategorie {} needs a steuersatz: {saetze}", k.schluessel),
            format!("Die Kategorie {} braucht einen Steuersatz: {saetze}", k.schluessel),
        ));
    }
    sqlx::query(
        "insert into produkt (mandant_id, id, name, einheit, preis_netto, kategorie, steuersatz, art, beschreibung, erstellt_am, archiviert_am)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         on conflict (id) do update set name = $3, einheit = $4, preis_netto = $5, kategorie = $6, steuersatz = $7,
           art = $8, beschreibung = $9, archiviert_am = $11",
    )
    .bind(ctx.target.id())
    .bind(p.produkt_id)
    .bind(&p.name)
    .bind(&p.einheit)
    .bind(p.preis_netto)
    .bind(&p.kategorie)
    .bind(p.steuersatz)
    .bind(text_von(&p.art))
    .bind(&p.beschreibung)
    .bind(p.erstellt_am)
    .bind(p.archiviert_am)
    .execute(ctx.db())
    .await?;
    Ok(p)
}

pub struct ProduktAnlegen;

impl Command for ProduktAnlegen {
    const NAME: &'static str = "product.create";
    const DESCRIPTION: &'static str = "Create a Produkt or Leistung: name, unit, net price, the revenue Kategorie (Konto and Steuerschlüssel) and its rate.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ProduktEingabe;
    type Output = Produkt;
    async fn handle(mut e: ProduktEingabe, ctx: &mut Ctx) -> Result<Produkt, Error> {
        e.produkt_id = None;
        produkt_speichern(ctx, e).await
    }
}

pub struct ProduktAendern;

impl Command for ProduktAendern {
    const NAME: &'static str = "product.update";
    const DESCRIPTION: &'static str = "Change a Produkt (produkt_id and the fields sent); applies to Entwürfe created afterwards, never to an issued Rechnung.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ProduktEingabe;
    type Output = Produkt;
    async fn handle(e: ProduktEingabe, ctx: &mut Ctx) -> Result<Produkt, Error> {
        if e.produkt_id.is_none() {
            return Err(validation("produkt_id is missing", "produkt_id fehlt."));
        }
        produkt_speichern(ctx, e).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProduktId {
    #[serde(rename = "product_id", alias = "produkt_id")]
    pub produkt_id: Uuid,
}

pub struct ProduktArchivieren;

impl Command for ProduktArchivieren {
    const NAME: &'static str = "product.archive";
    const DESCRIPTION: &'static str = "Archive a Produkt: no longer offered in the editor.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ProduktId;
    type Output = Produkt;
    async fn handle(p: ProduktId, ctx: &mut Ctx) -> Result<Produkt, Error> {
        let mut x = produkt(ctx, p.produkt_id).await?;
        x.archiviert_am.get_or_insert(ctx.now);
        sqlx::query("update produkt set archiviert_am = $2 where id = $1")
            .bind(x.produkt_id)
            .bind(x.archiviert_am)
            .execute(ctx.db())
            .await?;
        Ok(x)
    }
}

const PRODUKTE: Spalten = Spalten {
    text: &["name"],
    datum: Some("created_at"),
    kategorien: &["category", "archived"],
    sortierbar: &["name", "net_price"],
    csv: Some(&["name", "unit", "net_price", "category", "steuersatz", "kind"]),
};

pub struct ProduktListe;

impl Command for ProduktListe {
    const NAME: &'static str = "product.list";
    const DESCRIPTION: &'static str = "Produkte and Leistungen with search, filters, sorting and CSV.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&PRODUKTE);
    type Payload = Listenabfrage;
    type Output = Liste<Value>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Value>, Error> {
        let zeilen = produkte(ctx, None)
            .await?
            .into_iter()
            .map(|p| {
                let mut v = serde_json::to_value(&p).unwrap_or_default();
                v["archived"] = json!(if p.archiviert_am.is_some() { "ja" } else { "nein" });
                v
            })
            .collect();
        q.anwenden(zeilen, &PRODUKTE)
    }
}
