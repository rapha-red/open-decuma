//! Books 3: Angebote (documents with a few fields, outside the books) and recurring Rechnungen
//! (a series whose runs the instance clock starts), plus what the clock asks a Mandant for
//! (ADR 0029).

use chrono::{Months, NaiveDate};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::{Actor, Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::automatik::{Ausgelassen, Posten};
use crate::eingang::Leer;
use crate::partner;
use crate::rechnung::{self, Leistungszeitraum, PositionEingabe, Rechnung, RechnungEingabe};
use crate::{betrieb, internal, json, not_found, validation};

/// Records the Mandant for the instance clock (series, automatic Mahnungen).
pub(crate) async fn takt_melden(ctx: &mut Ctx) -> Result<(), Error> {
    sqlx::query("insert into takt (id) values ($1) on conflict do nothing")
        .bind(ctx.target.id())
        .execute(ctx.db())
        .await?;
    Ok(())
}

// ---------- Angebote ----------

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Angebot {
    #[serde(rename = "quote_id")]
    pub angebot_id: Uuid,
    #[serde(rename = "customer_id")]
    pub kunde_id: Uuid,
    #[serde(rename = "customer")]
    pub kunde: String,
    #[serde(rename = "number")]
    pub nummer: Option<String>,
    #[serde(rename = "name")]
    pub bezeichnung: Option<String>,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    #[serde(rename = "valid_until")]
    pub gueltig_bis: Option<NaiveDate>,
    pub netto: Betrag,
    pub steuersatz: Betrag,
    pub brutto: Betrag,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "pages")]
    pub seiten: Vec<String>,
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Option<Uuid>,
    #[serde(rename = "created_at")]
    pub erstellt_am: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AngebotEingabe {
    /// Only for quote.update.
    #[serde(default)]
    #[serde(rename = "quote_id")]
    pub angebot_id: Option<Uuid>,
    #[serde(default)]
    #[serde(rename = "customer_id")]
    pub kunde_id: Option<Uuid>,
    #[serde(default)]
    #[serde(rename = "date")]
    pub datum: Option<NaiveDate>,
    #[serde(default)]
    pub netto: Option<Betrag>,
    #[serde(default)]
    pub steuersatz: Option<Betrag>,
    #[serde(default)]
    #[serde(rename = "valid_until")]
    pub gueltig_bis: Option<NaiveDate>,
    #[serde(default)]
    #[serde(rename = "number")]
    pub nummer: Option<String>,
    #[serde(default)]
    #[serde(rename = "name")]
    pub bezeichnung: Option<String>,
    /// Files stored through POST /v1/files.
    #[serde(default)]
    #[serde(rename = "pages")]
    pub seiten: Option<Vec<String>>,
}

type AngebotRow = (
    Uuid,
    Uuid,
    String,
    Option<String>,
    Option<String>,
    NaiveDate,
    Option<NaiveDate>,
    Betrag,
    Betrag,
    String,
    Vec<Vec<u8>>,
    Option<Uuid>,
    chrono::DateTime<chrono::Utc>,
);

async fn angebote(ctx: &mut Ctx, nur: Option<Uuid>) -> Result<Vec<Angebot>, Error> {
    let rows: Vec<AngebotRow> = sqlx::query_as(
        "select a.id, a.kunde_id, g.name, a.nummer, a.bezeichnung, a.datum, a.gueltig_bis, a.netto, a.steuersatz, a.zustand,
           a.seiten, (select r.id from rechnung r where r.angebot_id = a.id order by r.erstellt_am limit 1), a.erstellt_am
         from angebot a join geschaeftspartner g on g.id = a.kunde_id where $1::uuid is null or a.id = $1
         order by a.datum desc, a.id",
    )
    .bind(nur)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Angebot {
            angebot_id: r.0,
            kunde_id: r.1,
            kunde: r.2,
            nummer: r.3,
            bezeichnung: r.4,
            datum: r.5,
            gueltig_bis: r.6,
            brutto: r.7 + crate::regeln::steuer_aus_netto(r.7, r.8),
            netto: r.7,
            steuersatz: r.8,
            zustand: r.9,
            seiten: r.10.iter().map(hex::encode).collect(),
            rechnung_id: r.11,
            erstellt_am: r.12,
        })
        .collect())
}

async fn angebot(ctx: &mut Ctx, id: Uuid) -> Result<Angebot, Error> {
    angebote(ctx, Some(id))
        .await?
        .pop()
        .ok_or_else(|| not_found("Angebot", "Dieses Angebot"))
}

async fn angebot_speichern(ctx: &mut Ctx, e: AngebotEingabe) -> Result<Angebot, Error> {
    let alt = match e.angebot_id {
        Some(id) => Some(angebot(ctx, id).await?),
        None => None,
    };
    let kunde_id = e
        .kunde_id
        .or(alt.as_ref().map(|a| a.kunde_id))
        .ok_or_else(|| validation("kunde_id is missing", "kunde_id fehlt."))?;
    partner::einer(ctx, kunde_id).await?;
    let datum = e.datum.or(alt.as_ref().map(|a| a.datum)).unwrap_or_else(|| ctx.heute());
    let netto = e
        .netto
        .or(alt.as_ref().map(|a| a.netto))
        .ok_or_else(|| validation("the net amount is missing", "Der Nettobetrag fehlt."))?;
    let satz = e
        .steuersatz
        .or(alt.as_ref().map(|a| a.steuersatz))
        .ok_or_else(|| validation("the tax rate is missing", "Der Steuersatz fehlt."))?;
    let seiten: Vec<Vec<u8>> = match &e.seiten {
        Some(s) => s.iter().map(|h| rechnung::hash_hex(h)).collect::<Result<_, _>>()?,
        None => alt
            .as_ref()
            .map_or(Ok(vec![]), |a| a.seiten.iter().map(|h| rechnung::hash_hex(h)).collect())?,
    };
    let id = e.angebot_id.unwrap_or_else(Uuid::new_v4);
    sqlx::query(
        "insert into angebot (mandant_id, id, kunde_id, nummer, bezeichnung, datum, gueltig_bis, netto, steuersatz, zustand, seiten, erstellt_am)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, 'offen', $10, $11)
         on conflict (id) do update set kunde_id = $3, nummer = $4, bezeichnung = $5, datum = $6, gueltig_bis = $7,
           netto = $8, steuersatz = $9, seiten = $10",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(kunde_id)
    .bind(e.nummer.or(alt.as_ref().and_then(|a| a.nummer.clone())))
    .bind(e.bezeichnung.or(alt.as_ref().and_then(|a| a.bezeichnung.clone())))
    .bind(datum)
    .bind(e.gueltig_bis.or(alt.as_ref().and_then(|a| a.gueltig_bis)))
    .bind(netto.round_dp(2))
    .bind(satz)
    .bind(&seiten)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    angebot(ctx, id).await
}

pub struct AngebotAnlegen;

impl Command for AngebotAnlegen {
    const NAME: &'static str = "quote.create";
    const DESCRIPTION: &'static str = "Record an Angebot: Kunde, date, net amount, tax rate, valid until, number, optionally its document. Not part of the books.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AngebotEingabe;
    type Output = Angebot;
    async fn handle(mut e: AngebotEingabe, ctx: &mut Ctx) -> Result<Angebot, Error> {
        e.angebot_id = None;
        angebot_speichern(ctx, e).await
    }
}

pub struct AngebotAendern;

impl Command for AngebotAendern {
    const NAME: &'static str = "quote.update";
    const DESCRIPTION: &'static str = "Change an Angebot (angebot_id and the fields sent).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AngebotEingabe;
    type Output = Angebot;
    async fn handle(e: AngebotEingabe, ctx: &mut Ctx) -> Result<Angebot, Error> {
        if e.angebot_id.is_none() {
            return Err(validation("angebot_id is missing", "angebot_id fehlt."));
        }
        angebot_speichern(ctx, e).await
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AngebotZustand {
    Offen,
    Angenommen,
    Abgelehnt,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StatusPayload {
    #[serde(rename = "quote_id")]
    pub angebot_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: AngebotZustand,
}

pub struct AngebotStatus;

impl Command for AngebotStatus {
    const NAME: &'static str = "quote.set_status";
    const DESCRIPTION: &'static str = "Set an Angebot offen, angenommen or abgelehnt.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = StatusPayload;
    type Output = Angebot;
    async fn handle(p: StatusPayload, ctx: &mut Ctx) -> Result<Angebot, Error> {
        angebot(ctx, p.angebot_id).await?;
        sqlx::query("update angebot set zustand = $2 where id = $1")
            .bind(p.angebot_id)
            .bind(partner::text_von(&p.zustand))
            .execute(ctx.db())
            .await?;
        angebot(ctx, p.angebot_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AngebotId {
    #[serde(rename = "quote_id")]
    pub angebot_id: Uuid,
}

pub struct InRechnungUmwandeln;

impl Command for InRechnungUmwandeln {
    const NAME: &'static str = "quote.convert_to_invoice";
    const DESCRIPTION: &'static str = "Turn an accepted Angebot into the Entwurf of a Rechnung that names it (one position with its net amount; the treatment derived as for any position).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AngebotId;
    type Output = Rechnung;
    async fn handle(p: AngebotId, ctx: &mut Ctx) -> Result<Rechnung, Error> {
        let a = angebot(ctx, p.angebot_id).await?;
        if a.zustand != "angenommen" || a.rechnung_id.is_some() {
            return Err(Error::new(
                Code::Conflict,
                "only an accepted Angebot without a Rechnung is turned into one",
            )
            .de("Nur ein angenommenes Angebot ohne Rechnung wird umgewandelt.")
            .next("Set it to angenommen first, or open its Rechnung.")
            .next_de("Erst auf angenommen setzen, oder seine Rechnung öffnen."));
        }
        let nummer = a.nummer.clone().unwrap_or_else(|| rechnung::datum_text(a.datum));
        let e = RechnungEingabe {
            rechnung_id: None,
            betrieb_id: None,
            kunde_id: a.kunde_id,
            positionen: vec![PositionEingabe {
                produkt_id: None,
                bezeichnung: Some(
                    a.bezeichnung
                        .clone()
                        .unwrap_or_else(|| format!("Leistung laut Angebot {nummer}")),
                ),
                menge: Betrag::ONE,
                einheit: Some("pauschal".into()),
                preis_netto: Some(a.netto),
                kategorie: None,
                steuersatz: Some(a.steuersatz),
                service_kind: None,
                performed_in: None,
            }],
            leistungsdatum: None,
            leistungszeitraum: None,
            zahlungsziel_tage: None,
            text: Some(format!("Laut Angebot {nummer} vom {}.", rechnung::datum_text(a.datum))),
            angebot_id: Some(a.angebot_id),
            teilleistungen: false,
            zahlungstermin_vereinbart: false,
            art: None,
            anzahlungen: vec![],
            service_time_not_agreed: false,
            received_on: None,
        };
        let id = rechnung::entwurf_schreiben(ctx, e, "rechnung", (None, None, None)).await?;
        rechnung::lesen(ctx, id).await
    }
}

pub struct AngebotLesen;

impl Command for AngebotLesen {
    const NAME: &'static str = "quote.get";
    const DESCRIPTION: &'static str = "One Angebot with its state and the Rechnung made from it.";
    const KIND: Kind = Kind::Query;
    type Payload = AngebotId;
    type Output = Angebot;
    async fn handle(p: AngebotId, ctx: &mut Ctx) -> Result<Angebot, Error> {
        angebot(ctx, p.angebot_id).await
    }
}

const ANGEBOTE: Spalten = Spalten {
    text: &["number", "customer"],
    datum: Some("date"),
    kategorien: &["state"],
    sortierbar: &["date", "netto", "valid_until"],
    csv: Some(&[
        "number",
        "customer",
        "date",
        "valid_until",
        "netto",
        "steuersatz",
        "brutto",
        "state",
    ]),
};

pub struct AngebotListe;

impl Command for AngebotListe {
    const NAME: &'static str = "quote.list";
    const DESCRIPTION: &'static str = "Angebote with search, filter by state, sorting and CSV.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&ANGEBOTE);
    type Payload = Listenabfrage;
    type Output = Liste<Angebot>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Angebot>, Error> {
        let zeilen = angebote(ctx, None).await?;
        q.anwenden(zeilen, &ANGEBOTE)
    }
}

// ---------- recurring Rechnungen ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Intervall {
    Monat,
    Quartal,
    Jahr,
}

impl Intervall {
    pub fn monate(self) -> u32 {
        match self {
            Intervall::Monat => 1,
            Intervall::Quartal => 3,
            Intervall::Jahr => 12,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SerieEingabe {
    /// Only for recurring_invoice.update.
    #[serde(default)]
    #[serde(rename = "recurring_invoice_id")]
    pub serie_id: Option<Uuid>,
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(default)]
    #[serde(rename = "customer_id")]
    pub kunde_id: Option<Uuid>,
    #[serde(default)]
    #[serde(rename = "line_items", alias = "positionen")]
    pub positionen: Option<Vec<PositionEingabe>>,
    #[serde(default)]
    pub intervall: Option<Intervall>,
    #[serde(default)]
    pub erster_lauf: Option<NaiveDate>,
    #[serde(default)]
    #[serde(rename = "last_day")]
    pub letzter_tag: Option<NaiveDate>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub zahlungsziel_tage: Option<i32>,
    #[serde(default)]
    pub ausstellen: Option<bool>,
    #[serde(default)]
    pub senden: Option<bool>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "SerieLauf")]
pub struct Lauf {
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Option<Uuid>,
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Option<Uuid>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct NaechsterLauf {
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub netto: Option<Betrag>,
    pub brutto: Option<Betrag>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Serie {
    #[serde(rename = "recurring_invoice_id")]
    pub serie_id: Uuid,
    pub betrieb_id: Uuid,
    #[serde(rename = "customer_id")]
    pub kunde_id: Uuid,
    #[serde(rename = "customer")]
    pub kunde: String,
    #[serde(rename = "line_items", alias = "positionen")]
    pub positionen: Vec<PositionEingabe>,
    pub intervall: Intervall,
    pub erster_lauf: NaiveDate,
    #[serde(rename = "last_day")]
    pub letzter_tag: Option<NaiveDate>,
    pub text: Option<String>,
    pub zahlungsziel_tage: Option<i32>,
    pub ausstellen: bool,
    pub senden: bool,
    #[serde(rename = "state")]
    pub zustand: String,
    /// Why the series is paused when it is not the person: the reason of `automation.pause`
    /// (`downgrade`); null when running or paused by a person.
    #[serde(rename = "paused_by")]
    pub pausiert_durch: Option<String>,
    pub naechster_lauf: Option<NaechsterLauf>,
    pub naechste_termine: Vec<NaiveDate>,
    pub laeufe: Vec<Lauf>,
    #[serde(skip)]
    ab: NaiveDate,
}

impl Serie {
    /// The k-th date of the series (0 is the first run).
    fn termin(&self, k: u32) -> Option<NaiveDate> {
        self.erster_lauf
            .checked_add_months(Months::new(self.intervall.monate() * k))
    }
    /// The dates from `ab` on that are not run yet, within the last day.
    fn offene(&self) -> impl Iterator<Item = NaiveDate> + '_ {
        (0..)
            .map_while(|k| self.termin(k))
            .take_while(|d| self.letzter_tag.is_none_or(|l| *d <= l))
            .filter(|d| *d >= self.ab && !self.laeufe.iter().any(|l| l.datum == *d))
    }
}

type SerieRow = (
    Uuid,
    Uuid,
    Uuid,
    String,
    Value,
    String,
    NaiveDate,
    Option<NaiveDate>,
    Option<String>,
    Option<i32>,
    bool,
    bool,
    Option<chrono::DateTime<chrono::Utc>>,
    NaiveDate,
    Option<String>,
);

async fn serien(ctx: &mut Ctx, nur: Option<Uuid>) -> Result<Vec<Serie>, Error> {
    let rows: Vec<SerieRow> = sqlx::query_as(
        "select s.id, s.betrieb_id, s.kunde_id, g.name, s.positionen, s.intervall, s.erster_lauf, s.letzter_tag, s.text,
           s.zahlungsziel_tage, s.ausstellen, s.senden, s.pausiert_am, s.ab, s.pausiert_durch
         from serie s join geschaeftspartner g on g.id = s.kunde_id where $1::uuid is null or s.id = $1 order by s.erstellt_am, s.id",
    )
    .bind(nur)
    .fetch_all(ctx.db())
    .await?;
    let laeufe: Vec<(Uuid, NaiveDate, Option<Uuid>, Option<Uuid>)> =
        sqlx::query_as("select serie_id, datum, rechnung_id, rueckfrage_id from serie_lauf order by datum")
            .fetch_all(ctx.db())
            .await?;
    let heute = ctx.heute();
    let mut out = vec![];
    for r in rows {
        let mut s = Serie {
            serie_id: r.0,
            betrieb_id: r.1,
            kunde_id: r.2,
            kunde: r.3,
            positionen: serde_json::from_value(r.4).map_err(internal)?,
            intervall: partner::aus_text(&r.5)?,
            erster_lauf: r.6,
            letzter_tag: r.7,
            text: r.8,
            zahlungsziel_tage: r.9,
            ausstellen: r.10,
            senden: r.11,
            zustand: String::new(),
            pausiert_durch: r.14,
            naechster_lauf: None,
            naechste_termine: vec![],
            laeufe: laeufe
                .iter()
                .filter(|l| l.0 == r.0)
                .map(|l| Lauf {
                    datum: l.1,
                    rechnung_id: l.2,
                    rueckfrage_id: l.3,
                })
                .collect(),
            ab: r.13,
        };
        let termine: Vec<NaiveDate> = s.offene().filter(|d| *d >= heute).take(3).collect();
        let naechster = s.offene().next();
        s.zustand = if r.12.is_some() {
            "pausiert"
        } else if naechster.is_none() {
            "beendet"
        } else {
            "aktiv"
        }
        .into();
        s.naechste_termine = termine;
        if let Some(d) = naechster.filter(|_| s.zustand == "aktiv") {
            let (netto, brutto) = match betrag_heute(ctx, &s).await {
                Ok(sum) => (Some(sum.netto), Some(sum.brutto)),
                Err(_) => (None, None),
            };
            s.naechster_lauf = Some(NaechsterLauf {
                datum: d,
                netto,
                brutto,
            });
        }
        out.push(s);
    }
    Ok(out)
}

/// The amount of a run with the prices of today.
async fn betrag_heute(ctx: &mut Ctx, s: &Serie) -> Result<rechnung::Summen, Error> {
    let kunde = partner::einer(ctx, s.kunde_id).await?;
    let heute = ctx.heute();
    let (pos, _) = rechnung::behandeln(ctx, &kunde, &s.positionen, heute).await?;
    Ok(rechnung::summen(&pos))
}

async fn serie(ctx: &mut Ctx, id: Uuid) -> Result<Serie, Error> {
    serien(ctx, Some(id))
        .await?
        .pop()
        .ok_or_else(|| not_found("Serie", "Diese Serie"))
}

async fn serie_speichern(ctx: &mut Ctx, e: SerieEingabe) -> Result<Serie, Error> {
    let alt = match e.serie_id {
        Some(id) => Some(serie(ctx, id).await?),
        None => None,
    };
    // A series issues and sends later in the installation's name: an API-Schlüssel sets that up only
    // within its own Freigabeklassen (the pattern of the Regeln), also when it changes a series that does.
    if e.senden.or(alt.as_ref().map(|a| a.senden)) == Some(true) {
        decuma_mandant::richtlinie::schluessel_klasse(ctx, Some(Freigabeklasse::ExternalCommunication)).await?;
    }
    if e.ausstellen.or(alt.as_ref().map(|a| a.ausstellen)) == Some(true) {
        decuma_mandant::richtlinie::schluessel_klasse(ctx, Some(Freigabeklasse::LedgerWrite)).await?;
    }
    let betrieb = match &alt {
        Some(a) => a.betrieb_id,
        None => betrieb(ctx, e.betrieb_id).await?,
    };
    let fehlt = |w: &str| validation(format!("{w} is missing"), format!("{w} fehlt."));
    let kunde_id = e
        .kunde_id
        .or(alt.as_ref().map(|a| a.kunde_id))
        .ok_or_else(|| fehlt("kunde_id"))?;
    let positionen = e
        .positionen
        .or(alt.as_ref().map(|a| a.positionen.clone()))
        .ok_or_else(|| fehlt("positionen"))?;
    let intervall = e
        .intervall
        .or(alt.as_ref().map(|a| a.intervall))
        .ok_or_else(|| fehlt("intervall"))?;
    let erster = e
        .erster_lauf
        .or(alt.as_ref().map(|a| a.erster_lauf))
        .ok_or_else(|| fehlt("erster_lauf"))?;
    // The positions must resolve today: the same check a run makes.
    let kunde = partner::einer(ctx, kunde_id).await?;
    let heute = ctx.heute();
    rechnung::behandeln(ctx, &kunde, &positionen, erster.max(heute)).await?;
    let id = e.serie_id.unwrap_or_else(Uuid::new_v4);
    sqlx::query(
        "insert into serie (mandant_id, id, betrieb_id, kunde_id, positionen, intervall, erster_lauf, letzter_tag, text,
           zahlungsziel_tage, ausstellen, senden, ab, erstellt_am)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $7, $13)
         on conflict (id) do update set kunde_id = $4, positionen = $5, intervall = $6, erster_lauf = $7, letzter_tag = $8,
           text = $9, zahlungsziel_tage = $10, ausstellen = $11, senden = $12",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(betrieb)
    .bind(kunde_id)
    .bind(json(&positionen)?)
    .bind(partner::text_von(&intervall))
    .bind(erster)
    .bind(e.letzter_tag.or(alt.as_ref().and_then(|a| a.letzter_tag)))
    .bind(e.text.or(alt.as_ref().and_then(|a| a.text.clone())))
    .bind(e.zahlungsziel_tage.or(alt.as_ref().and_then(|a| a.zahlungsziel_tage)))
    .bind(e.ausstellen.or(alt.as_ref().map(|a| a.ausstellen)).unwrap_or(false))
    .bind(e.senden.or(alt.as_ref().map(|a| a.senden)).unwrap_or(false))
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    takt_melden(ctx).await?;
    serie(ctx, id).await
}

pub struct SerieAnlegen;

impl Command for SerieAnlegen {
    const NAME: &'static str = "recurring_invoice.create";
    const DESCRIPTION: &'static str = "Create a series of Rechnungen: Kunde, positions, interval (monat, quartal, jahr), first run, last day or none; optionally issued and sent by the series where the Freigaberichtlinie allows it.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = SerieEingabe;
    type Output = Serie;
    async fn handle(mut e: SerieEingabe, ctx: &mut Ctx) -> Result<Serie, Error> {
        e.serie_id = None;
        serie_speichern(ctx, e).await
    }
}

pub struct SerieAendern;

impl Command for SerieAendern {
    const NAME: &'static str = "recurring_invoice.update";
    const DESCRIPTION: &'static str = "Change a series (serie_id and the fields sent); applies from the next run.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = SerieEingabe;
    type Output = Serie;
    async fn handle(e: SerieEingabe, ctx: &mut Ctx) -> Result<Serie, Error> {
        if e.serie_id.is_none() {
            return Err(validation("serie_id is missing", "serie_id fehlt."));
        }
        serie_speichern(ctx, e).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SerieId {
    #[serde(rename = "recurring_invoice_id")]
    pub serie_id: Uuid,
}

pub struct SeriePausieren;

impl Command for SeriePausieren {
    const NAME: &'static str = "recurring_invoice.pause";
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Pause a series: it creates nothing until it is resumed.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = SerieId;
    type Output = Serie;
    async fn handle(p: SerieId, ctx: &mut Ctx) -> Result<Serie, Error> {
        serie(ctx, p.serie_id).await?;
        sqlx::query("update serie set pausiert_am = coalesce(pausiert_am, $2), pausiert_durch = null where id = $1")
            .bind(p.serie_id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        serie(ctx, p.serie_id).await
    }
}

pub struct SerieFortsetzen;

impl Command for SerieFortsetzen {
    const NAME: &'static str = "recurring_invoice.resume";
    const DESCRIPTION: &'static str = "Resume a paused series; the runs missed while paused are not caught up.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = SerieId;
    type Output = Serie;
    async fn handle(p: SerieId, ctx: &mut Ctx) -> Result<Serie, Error> {
        serie(ctx, p.serie_id).await?;
        let heute = ctx.heute();
        sqlx::query(
            "update serie set pausiert_am = null, pausiert_durch = null, ab = greatest(ab, $2) where id = $1 and pausiert_am is not null",
        )
        .bind(p.serie_id)
        .bind(heute)
        .execute(ctx.db())
        .await?;
        serie(ctx, p.serie_id).await
    }
}

/// Pauses every running series with the reason (a series a person paused has none and stays so).
pub async fn pausieren_alle(ctx: &mut Ctx, grund: &str) -> Result<Vec<Posten>, Error> {
    let mut out = vec![];
    for s in serien(ctx, None).await?.into_iter().filter(|s| s.zustand == "aktiv") {
        sqlx::query("update serie set pausiert_am = $2, pausiert_durch = $3 where id = $1")
            .bind(s.serie_id)
            .bind(ctx.now)
            .bind(grund)
            .execute(ctx.db())
            .await?;
        out.push(Posten {
            art: "serie".into(),
            id: Some(s.serie_id),
            name: format!("Wiederkehrende Rechnung an {}", s.kunde),
            ausgelassen: vec![],
        });
    }
    Ok(out)
}

/// The series paused with the reason and the runs of earlier days that fell due meanwhile (one due
/// today still runs after the resume).
pub async fn pausierte(ctx: &mut Ctx, grund: Option<&str>) -> Result<Vec<Posten>, Error> {
    let heute = ctx.heute();
    Ok(serien(ctx, None)
        .await?
        .into_iter()
        .filter(|s| {
            s.pausiert_durch
                .as_deref()
                .is_some_and(|g| grund.is_none_or(|x| x == g))
        })
        .map(|s| Posten {
            art: "serie".into(),
            id: Some(s.serie_id),
            name: format!("Wiederkehrende Rechnung an {}", s.kunde),
            ausgelassen: s
                .offene()
                .take_while(|d| *d < heute)
                .map(|datum| Ausgelassen { datum, bezug: None })
                .collect(),
        })
        .collect())
}

/// Runs again from today on, as `recurring_invoice.resume`: what fell due meanwhile is not caught up.
pub async fn fortsetzen_alle(ctx: &mut Ctx, grund: &str) -> Result<(), Error> {
    let heute = ctx.heute();
    sqlx::query(
        "update serie set pausiert_am = null, pausiert_durch = null, ab = greatest(ab, $2) where pausiert_durch = $1",
    )
    .bind(grund)
    .bind(heute)
    .execute(ctx.db())
    .await?;
    Ok(())
}

pub struct SerieLesen;

impl Command for SerieLesen {
    const NAME: &'static str = "recurring_invoice.get";
    const DESCRIPTION: &'static str =
        "One series with its state, the next run with its amount, the next three dates and the runs so far.";
    const KIND: Kind = Kind::Query;
    type Payload = SerieId;
    type Output = Serie;
    async fn handle(p: SerieId, ctx: &mut Ctx) -> Result<Serie, Error> {
        serie(ctx, p.serie_id).await
    }
}

const SERIEN: Spalten = Spalten {
    text: &["customer"],
    datum: None,
    kategorien: &["state", "intervall"],
    sortierbar: &["erster_lauf"],
    csv: None,
};

pub struct SerieListe;

impl Command for SerieListe {
    const NAME: &'static str = "recurring_invoice.list";
    const DESCRIPTION: &'static str = "The series of recurring Rechnungen.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&SERIEN);
    type Payload = Listenabfrage;
    type Output = Liste<Serie>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Serie>, Error> {
        let zeilen = serien(ctx, None).await?;
        q.anwenden(zeilen, &SERIEN)
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "SerieAusfuehrenPayload")]
#[serde(deny_unknown_fields)]
pub struct AusfuehrenPayload {
    #[serde(rename = "recurring_invoice_id")]
    pub serie_id: Uuid,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Ausgefuehrt {
    #[serde(rename = "recurring_invoice_id")]
    pub serie_id: Uuid,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    #[serde(rename = "invoice_id")]
    pub rechnung_id: Option<Uuid>,
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Option<Uuid>,
}

pub struct SerieAusfuehren;

impl Command for SerieAusfuehren {
    const NAME: &'static str = "recurring_invoice.execute";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str = "One run of a series on a due date, started by the instance clock only: the Entwurf with the values of the day, or the question serie_unvollstaendig when it cannot be made.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AusfuehrenPayload;
    type Output = Ausgefuehrt;
    async fn handle(p: AusfuehrenPayload, ctx: &mut Ctx) -> Result<Ausgefuehrt, Error> {
        if !matches!(ctx.actor, Actor::System { .. }) {
            return Err(Error::new(Code::NotAllowed, "a run is started by the instance clock")
                .de("Einen Lauf startet die Uhr der Installation."));
        }
        let s = serie(ctx, p.serie_id).await?;
        let heute = ctx.heute();
        if s.zustand != "aktiv" || p.datum > heute || !s.offene().any(|d| d == p.datum) {
            return Err(Error::new(Code::Conflict, "this run is not due").de("Dieser Lauf ist nicht fällig."));
        }
        let k = (0..).find(|k| s.termin(*k) == Some(p.datum)).unwrap_or(0);
        let naechster = s.termin(k + 1).unwrap_or(p.datum);
        let bis = naechster.pred_opt().unwrap_or(p.datum).max(p.datum);
        let e = RechnungEingabe {
            rechnung_id: None,
            betrieb_id: Some(s.betrieb_id),
            kunde_id: s.kunde_id,
            positionen: s.positionen.clone(),
            leistungsdatum: None,
            leistungszeitraum: Some(Leistungszeitraum { von: p.datum, bis }),
            zahlungsziel_tage: s.zahlungsziel_tage,
            text: s.text.clone(),
            angebot_id: None,
            teilleistungen: false,
            zahlungstermin_vereinbart: false,
            art: None,
            anzahlungen: vec![],
            service_time_not_agreed: false,
            received_on: None,
        };
        let (rechnung_id, rueckfrage_id) = match rechnung::entwurf_schreiben(
            ctx,
            e,
            "rechnung",
            (None, None, Some(s.serie_id)),
        )
        .await
        {
            Ok(id) => (Some(id), None),
            Err(err) if err.code == Code::Validation || err.code == Code::NotFound => {
                let vorgang = crate::eingang::vorgang_anlegen(ctx, s.betrieb_id).await?;
                let grund = err.detail(decuma_commands::Sprache::De).to_string();
                let r = crate::eingang::rueckfrage_anlegen(
                    ctx,
                    vorgang,
                    "serie_unvollstaendig",
                    &["erledigt"],
                    json!({
                        "serie_id": s.serie_id.to_string(),
                        "frage_de": format!("Die wiederkehrende Rechnung an {} vom {} ließ sich nicht erstellen: {grund}", s.kunde, rechnung::datum_text(p.datum)),
                        "frage_en": format!("The recurring Rechnung to {} of {} could not be created: {}", s.kunde, p.datum, err.detail(decuma_commands::Sprache::En)),
                        "zeile": format!("Wiederkehrende Rechnung an {}", s.kunde),
                    }),
                )
                .await?;
                (None, Some(r))
            }
            Err(err) => return Err(err),
        };
        sqlx::query("insert into serie_lauf (mandant_id, serie_id, datum, rechnung_id, rueckfrage_id, am) values ($1, $2, $3, $4, $5, $6)")
            .bind(ctx.target.id())
            .bind(s.serie_id)
            .bind(p.datum)
            .bind(rechnung_id)
            .bind(rueckfrage_id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        Ok(Ausgefuehrt {
            serie_id: s.serie_id,
            datum: p.datum,
            rechnung_id,
            rueckfrage_id,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct FaelligerLauf {
    #[serde(rename = "recurring_invoice_id")]
    pub serie_id: Uuid,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub ausstellen: bool,
    pub senden: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "SerieFaellig")]
pub struct Faellig {
    pub laeufe: Vec<FaelligerLauf>,
    /// The due dates of recurring expenses (Fixkosten) without an expected expense yet.
    #[serde(rename = "recurring_expense")]
    pub fixkosten: Vec<crate::fixkosten::FaelligerTermin>,
    pub mahnungen: Vec<Uuid>,
    pub mahnungen_senden: bool,
}

pub struct EinnahmenFaellig;

impl Command for EinnahmenFaellig {
    const NAME: &'static str = "schedule.due";
    const DESCRIPTION: &'static str = "What the instance clock does for this Mandant today: the due runs of series and of recurring expenses, and the Rechnungen whose next Mahnung level falls due when automatic drafts are on.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Faellig;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Faellig, Error> {
        let heute = ctx.heute();
        let mut laeufe = vec![];
        for s in serien(ctx, None).await?.into_iter().filter(|s| s.zustand == "aktiv") {
            for datum in s.offene().take_while(|d| *d <= heute) {
                laeufe.push(FaelligerLauf {
                    serie_id: s.serie_id,
                    datum,
                    ausstellen: s.ausstellen,
                    senden: s.senden,
                });
            }
        }
        let (mahnungen, mahnungen_senden) = crate::mahnung::faellige(ctx).await?;
        Ok(Faellig {
            laeufe,
            fixkosten: crate::fixkosten::faellige(ctx).await?,
            mahnungen,
            mahnungen_senden,
        })
    }
}
