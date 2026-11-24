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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EFormat {
    Zugferd,
    Xrechnung,
    Pdf,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeschaeftspartnerEingabe {
    /// Only for geschaeftspartner.aendern.
    #[serde(default)]
    pub geschaeftspartner_id: Option<Uuid>,
    #[serde(default)]
    pub rollen: Option<Vec<PartnerRolle>>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub nummer: Option<String>,
    #[serde(default)]
    pub strasse: Option<String>,
    #[serde(default)]
    pub plz: Option<String>,
    #[serde(default)]
    pub ort: Option<String>,
    /// ISO 3166 alpha-2, default DE.
    #[serde(default)]
    pub land: Option<String>,
    /// Stated, not derived: the product keeps no list of member states. Default inland for DE.
    #[serde(default)]
    pub sitz: Option<Sitz>,
    #[serde(default)]
    pub email_rechnung: Option<String>,
    #[serde(default)]
    pub ust_idnr: Option<String>,
    #[serde(default)]
    pub steuernummer: Option<String>,
    #[serde(default)]
    pub zahlungsziel_tage: Option<i32>,
    #[serde(default)]
    pub kundenart: Option<Kundenart>,
    #[serde(default)]
    pub leitweg_id: Option<String>,
    #[serde(default)]
    pub e_rechnung: Option<EFormat>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct UstIdErgebnis {
    pub ust_idnr: String,
    /// bestaetigt, ungueltig or nicht_moeglich.
    pub ergebnis: String,
    pub geprueft_am: DateTime<Utc>,
    /// fake (decuma dev) or nicht_verfuegbar (no connection to the official service in this build).
    pub quelle: String,
    pub folge: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Geschaeftspartner {
    pub geschaeftspartner_id: Uuid,
    pub rollen: Vec<PartnerRolle>,
    pub name: String,
    pub nummer: Option<String>,
    pub strasse: Option<String>,
    pub plz: Option<String>,
    pub ort: Option<String>,
    pub land: String,
    pub sitz: Sitz,
    pub email_rechnung: Option<String>,
    pub ust_idnr: Option<String>,
    pub steuernummer: Option<String>,
    pub zahlungsziel_tage: Option<i32>,
    pub kundenart: Option<Kundenart>,
    pub ustid_pruefung: Option<UstIdErgebnis>,
    /// BT-10 of an XRechnung for a public buyer (kb e-rechnung-erzeugen, 4.1).
    #[serde(default)]
    pub leitweg_id: Option<String>,
    /// The e-invoice format the Kunde gets: zugferd, xrechnung or pdf; absent: derived (contract).
    #[serde(default)]
    pub e_rechnung: Option<EFormat>,
    pub erstellt_am: DateTime<Utc>,
    pub archiviert_am: Option<DateTime<Utc>>,
}

impl Geschaeftspartner {
    pub fn ist_kunde(&self) -> bool {
        self.rollen.contains(&PartnerRolle::Kunde)
    }
    /// The row of the list: role and archive state as categorical columns.
    fn zeile(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        v["rolle"] = json!(self.rollen.iter().map(text_von).collect::<Vec<_>>());
        v["archiviert"] = json!(if self.archiviert_am.is_some() { "ja" } else { "nein" });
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
  steuernummer, zahlungsziel_tage, kundenart, ustid_pruefung, leitweg_id, e_rechnung, erstellt_am, archiviert_am
  from geschaeftspartner";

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
        kundenart: kundenart.as_deref().map(aus_text).transpose()?,
        ustid_pruefung: pruefung.map(serde_json::from_value).transpose().map_err(internal)?,
        leitweg_id: z.try_get("leitweg_id")?,
        e_rechnung: z
            .try_get::<Option<String>, _>("e_rechnung")?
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
        kundenart: None,
        ustid_pruefung: None,
        leitweg_id: None,
        e_rechnung: None,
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
    if e.kundenart.is_some() {
        g.kundenart = e.kundenart;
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
           leitweg_id, e_rechnung)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20)
         on conflict (id) do update set rollen = $3, name = $4, nummer = $5, strasse = $6, plz = $7, ort = $8,
           land = $9, sitz = $10, email_rechnung = $11, ust_idnr = $12, steuernummer = $13, zahlungsziel_tage = $14,
           kundenart = $15, ustid_pruefung = $16, archiviert_am = $18, leitweg_id = $19, e_rechnung = $20",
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
    .execute(ctx.db())
    .await?;
    Ok(())
}

const FOLGE_EN: &str = "Without a confirmation by the Bundeszentralamt für Steuern (§ 18e UStG) you may not rely on the USt-IdNr. for a turnover without German tax (Abschnitt 3a.2 Abs. 9 UStAE); confirm it before the first Rechnung.";
const FOLGE_DE: &str = "Ohne Bestätigung durch das Bundeszentralamt für Steuern (§ 18e UStG) darfst du dich für einen Umsatz ohne deutsche Steuer nicht auf die USt-IdNr. verlassen (Abschnitt 3a.2 Abs. 9 UStAE); lass sie vor der ersten Rechnung bestätigen.";

/// Asks the port; never refuses for the answer.
pub(crate) async fn pruefen(ctx: &mut Ctx, nummer: &str) -> UstIdErgebnis {
    let (ergebnis, quelle) = match ctx.services.get::<UstIdPruefung>() {
        Ok(p) => match p.0.pruefen(nummer).await {
            Ok(true) => ("bestaetigt", "fake"),
            Ok(false) => ("ungueltig", "fake"),
            Err(_) => ("nicht_moeglich", "fake"),
        },
        Err(_) => ("nicht_moeglich", "nicht_verfuegbar"),
    };
    UstIdErgebnis {
        ust_idnr: nummer.into(),
        ergebnis: ergebnis.into(),
        geprueft_am: ctx.now,
        quelle: quelle.into(),
        folge: (ergebnis != "bestaetigt").then(|| ctx.sprache.pick(FOLGE_EN, FOLGE_DE).to_string()),
    }
}

/// At issuing: a confirmation must exist from before the day of the service (kb
/// ust-idnr-pruefung.md, "Folgen für die Software"); else the warning, never a refusal.
pub(crate) fn warnen_ustid_am(ctx: &mut Ctx, g: &Geschaeftspartner, leistung: chrono::NaiveDate) {
    let rechtzeitig = g
        .ustid_pruefung
        .as_ref()
        .is_some_and(|p| p.ergebnis == "bestaetigt" && p.geprueft_am.date_naive() <= leistung);
    if g.ust_idnr.is_some() && !rechtzeitig {
        let n = g.ust_idnr.clone().unwrap_or_default();
        ctx.warn(
            "ustidnr_nicht_bestaetigt",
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
            "ustidnr_nicht_bestaetigt",
            &format!("USt-IdNr. {n} of {} is not confirmed. {FOLGE_EN}", g.name),
            &format!("Die USt-IdNr. {n} von {} ist nicht bestätigt. {FOLGE_DE}", g.name),
        );
    }
}

/// Master data belong to the Mandant: several Betriebe are fine here.
pub(crate) fn mehrere_ok(e: Error) -> Result<Uuid, Error> {
    match e.code {
        Code::Validation => Ok(Uuid::nil()),
        _ => Err(e),
    }
}

pub struct Anlegen;

impl Command for Anlegen {
    const NAME: &'static str = "geschaeftspartner.anlegen";
    const DESCRIPTION: &'static str = "Create a Geschäftspartner: a Kunde, a Lieferant or both, with address, country and seat, e-mail for invoices, USt-IdNr., Steuernummer, payment term and, for a Kunde, business or consumer.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = GeschaeftspartnerEingabe;
    type Output = Geschaeftspartner;
    async fn handle(mut e: GeschaeftspartnerEingabe, ctx: &mut Ctx) -> Result<Geschaeftspartner, Error> {
        betrieb(ctx, None).await.or_else(mehrere_ok)?;
        e.geschaeftspartner_id = None;
        let mut g = zusammen(None, e, ctx.now)?;
        // § 18e UStG confirms foreign numbers: asked at once for an EU partner.
        if let Some(n) = g.ust_idnr.clone()
            && g.sitz == Sitz::Eu
        {
            g.ustid_pruefung = Some(pruefen(ctx, &n).await);
        }
        speichern(ctx, &g).await?;
        if g.sitz == Sitz::Eu {
            warnen_ustid(ctx, &g);
        }
        Ok(g)
    }
}

pub struct Aendern;

impl Command for Aendern {
    const NAME: &'static str = "geschaeftspartner.aendern";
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
        if let Some(n) = g.ust_idnr.clone()
            && g.sitz == Sitz::Eu
            && g.ustid_pruefung.is_none()
        {
            g.ustid_pruefung = Some(pruefen(ctx, &n).await);
        }
        speichern(ctx, &g).await?;
        if g.sitz == Sitz::Eu {
            warnen_ustid(ctx, &g);
        }
        Ok(g)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartnerId {
    pub geschaeftspartner_id: Uuid,
}

pub struct Archivieren;

impl Command for Archivieren {
    const NAME: &'static str = "geschaeftspartner.archivieren";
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

#[derive(Serialize, schemars::JsonSchema)]
pub struct PartnerBuchung {
    pub buchung_id: Uuid,
    pub nummer: i64,
    pub datum: chrono::NaiveDate,
    pub text: String,
    pub betrag: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PartnerAkte {
    #[serde(flatten)]
    pub partner: Geschaeftspartner,
    pub rechnungen: Vec<crate::rechnung::Rechnungszeile>,
    pub offene_posten: Vec<crate::zahlung::OffenerPosten>,
    pub buchungen: Vec<PartnerBuchung>,
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "geschaeftspartner.lesen";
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
        let rows: Vec<(Uuid, i64, chrono::NaiveDate, String, Betrag)> = sqlx::query_as(
            "select b.id, b.nummer, b.datum, b.text,
               coalesce((select sum(betrag) from buchungszeile z where z.buchung_id = b.id and z.seite = 'soll'), 0)
             from buchung b where b.id in (select buchung_id from buchung_partner where geschaeftspartner_id = $1
               union select buchung_id from rechnung where kunde_id = $1 and buchung_id is not null)
             order by b.nummer",
        )
        .bind(partner.geschaeftspartner_id)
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
    text: &["name", "nummer", "email_rechnung", "ust_idnr"],
    datum: Some("erstellt_am"),
    kategorien: &["rolle", "sitz", "archiviert"],
    sortierbar: &["name", "nummer", "erstellt_am"],
    csv: Some(&[
        "nummer",
        "name",
        "strasse",
        "plz",
        "ort",
        "land",
        "sitz",
        "email_rechnung",
        "ust_idnr",
        "steuernummer",
        "zahlungsziel_tage",
        "kundenart",
    ]),
};

pub struct ListeAbfrage;

impl Command for ListeAbfrage {
    const NAME: &'static str = "geschaeftspartner.liste";
    const DESCRIPTION: &'static str = "Kunden and Lieferanten (filter rolle) with search, filters, sorting and CSV.";
    const KIND: Kind = Kind::Query;
    type Payload = Listenabfrage;
    type Output = Liste<Value>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Value>, Error> {
        let zeilen: Vec<Value> = alle(ctx).await?.iter().map(Geschaeftspartner::zeile).collect();
        q.anwenden(zeilen, &PARTNER)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PruefenPayload {
    pub ust_idnr: String,
    #[serde(default)]
    pub geschaeftspartner_id: Option<Uuid>,
}

pub struct UstIdPruefen;

impl Command for UstIdPruefen {
    const NAME: &'static str = "ustidnr.pruefen";
    const DESCRIPTION: &'static str = "Ask the official confirmation of a foreign USt-IdNr. (§ 18e UStG) through its port; with geschaeftspartner_id the answer is stored on that record. Never refuses for the answer.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = PruefenPayload;
    type Output = UstIdErgebnis;
    async fn handle(p: PruefenPayload, ctx: &mut Ctx) -> Result<UstIdErgebnis, Error> {
        let n = p.ust_idnr.replace(' ', "").to_uppercase();
        let r = pruefen(ctx, &n).await;
        if let Some(id) = p.geschaeftspartner_id {
            let mut g = einer(ctx, id).await?;
            if g.ust_idnr.as_deref() == Some(n.as_str()) {
                g.ustid_pruefung = Some(r.clone());
                speichern(ctx, &g).await?;
            }
        }
        Ok(r)
    }
}

// ---------- CSV import ----------

const FELDER: [&str; 12] = [
    "name",
    "nummer",
    "strasse",
    "plz",
    "ort",
    "land",
    "sitz",
    "email_rechnung",
    "ust_idnr",
    "steuernummer",
    "zahlungsziel_tage",
    "kundenart",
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
        "nummer" | "kundennummer" | "kundennr" | "nr" | "lieferantennummer" => "nummer",
        "strasse" | "adresse" | "anschrift" | "strassehausnummer" => "strasse",
        "plz" | "postleitzahl" => "plz",
        "ort" | "stadt" => "ort",
        "land" | "laendercode" => "land",
        "sitz" => "sitz",
        "email" | "emailrechnung" | "rechnungsemail" | "mail" => "email_rechnung",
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
    pub inhalt: String,
    pub rolle: PartnerRolle,
    /// Column name to field or nicht_uebernehmen; absent: proposed from the column names.
    #[serde(default)]
    pub zuordnung: Option<std::collections::BTreeMap<String, String>>,
    /// For Kunden: the kundenart of every row without a value of its own. Absent: such a row is
    /// an error (no silent default).
    #[serde(default)]
    pub kundenart: Option<Kundenart>,
    pub vorschau: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ImportSpalte {
    pub spalte: usize,
    pub name: String,
    pub erster_wert: String,
    pub feld: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ImportZeile {
    pub zeile: usize,
    pub name: String,
    /// neu, schon_vorhanden or fehler.
    pub status: String,
    pub fehler: Option<String>,
    pub geschaeftspartner_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct PartnerImport {
    pub spalten: Vec<ImportSpalte>,
    pub zeilen: Vec<ImportZeile>,
    pub neu: usize,
    pub schon_vorhanden: usize,
    pub fehler: usize,
    pub ergebnis: String,
}

pub struct Importieren;

impl Command for Importieren {
    const NAME: &'static str = "geschaeftspartner.importieren";
    const DESCRIPTION: &'static str = "PartnerImport Kunden or Lieferanten from a CSV file (base64): columns mapped to fields (proposed from the names), each row new or existing; with vorschau nothing is written, else the new rows are created and existing records stay unchanged.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const IDEMPOTENT: bool = true;
    const SECRET: &'static [&'static str] = &["inhalt"];
    type Payload = ImportPayload;
    type Output = PartnerImport;
    async fn handle(p: ImportPayload, ctx: &mut Ctx) -> Result<PartnerImport, Error> {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(p.inhalt.as_bytes())
            .map_err(|_| validation("inhalt is not base64", "inhalt ist kein base64."))?;
        let text = crate::bankformat::latin1_oder_utf8(crate::bankformat::ohne_bom(&bytes));
        let kopf = text.lines().next().unwrap_or_default();
        let trenn = if kopf.matches(';').count() >= kopf.matches(',').count() {
            ';'
        } else {
            ','
        };
        let saetze = crate::bankformat::datensaetze(&text, trenn);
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
            m.insert("rollen".into(), json!([p.rolle]));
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
                "kunde_schon_vorhanden",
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
    pub produkt_id: Uuid,
    pub name: String,
    pub einheit: String,
    pub preis_netto: Betrag,
    pub kategorie: String,
    pub steuersatz: Option<Betrag>,
    pub art: ProduktArt,
    pub beschreibung: Option<String>,
    pub erstellt_am: DateTime<Utc>,
    pub archiviert_am: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProduktEingabe {
    /// Only for produkt.aendern.
    #[serde(default)]
    pub produkt_id: Option<Uuid>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub einheit: Option<String>,
    #[serde(default)]
    pub preis_netto: Option<Betrag>,
    #[serde(default)]
    pub kategorie: Option<String>,
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    #[serde(default)]
    pub art: Option<ProduktArt>,
    #[serde(default)]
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
        .next("Choose a Kategorie from kategorie.liste with richtung einnahme.")
        .next_de("Wähle eine Kategorie aus kategorie.liste mit richtung einnahme."));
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
    const NAME: &'static str = "produkt.anlegen";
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
    const NAME: &'static str = "produkt.aendern";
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
    pub produkt_id: Uuid,
}

pub struct ProduktArchivieren;

impl Command for ProduktArchivieren {
    const NAME: &'static str = "produkt.archivieren";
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
    datum: Some("erstellt_am"),
    kategorien: &["kategorie", "archiviert"],
    sortierbar: &["name", "preis_netto"],
    csv: Some(&["name", "einheit", "preis_netto", "kategorie", "steuersatz", "art"]),
};

pub struct ProduktListe;

impl Command for ProduktListe {
    const NAME: &'static str = "produkt.liste";
    const DESCRIPTION: &'static str = "Produkte and Leistungen with search, filters, sorting and CSV.";
    const KIND: Kind = Kind::Query;
    type Payload = Listenabfrage;
    type Output = Liste<Value>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Value>, Error> {
        let zeilen = produkte(ctx, None)
            .await?
            .into_iter()
            .map(|p| {
                let mut v = serde_json::to_value(&p).unwrap_or_default();
                v["archiviert"] = json!(if p.archiviert_am.is_some() { "ja" } else { "nein" });
                v
            })
            .collect();
        q.anwenden(zeilen, &PRODUKTE)
    }
}
