//! Gründung (Verwaltung 1, block 8; kb verwaltung/gruendung-steuerliche-erfassung.md): a Mandant
//! "in Gründung" with the three days (Beurkundung, Eintragung, Beginn der Tätigkeit; each may be
//! missing) and the checklist with its dates from `pflichten::checkliste`. The month for the
//! notification and the Fragebogen runs from the earliest event, named as the method.

use chrono::{Datelike, NaiveDate};
use decuma_buchhaltung::journal::{self, Neu, Seite};
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen;
use decuma_mandant::mandant::{Besteuerungsart, Voranmeldungszeitraum};
use decuma_mandant::voranmeldungszeitraum as vaz;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::einreichung::{self, Inhalt};
use crate::pflichten::{self as p, Schritt};
use crate::{conflict, internal, validation};

#[derive(Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "GruendungTage")]
pub struct Tage {
    #[serde(default)]
    pub beurkundung: Option<NaiveDate>,
    #[serde(default)]
    pub eintragung: Option<NaiveDate>,
    #[serde(default)]
    #[serde(rename = "start")]
    pub beginn: Option<NaiveDate>,
    /// Employees from the start: the Betriebsnummer comes before the first notice.
    #[serde(default)]
    pub erste_einstellung: Option<NaiveDate>,
    /// The day the Gewerbeanzeige was made ("angezeigt am").
    #[serde(default)]
    pub gewerbeanzeige_am: Option<NaiveDate>,
    /// The expected Umsatzsteuer of the year of the start (a planning figure of the founders); the
    /// Voranmeldungszeitraum of a start within the suspension of § 18 Abs. 2 Satz 4 UStG follows it.
    #[serde(default)]
    pub voraussichtliche_steuer: Option<Betrag>,
    /// How the activity began; asked before a Voranmeldungszeitraum is proposed. For a
    /// Vorratsgesellschaft `start` is the day its activity began, for a Firmenmantel the takeover.
    #[serde(default)]
    pub start_kind: Option<vaz::StartKind>,
    // Internal: catalog vw-gruend-019.
    /// Einzelunternehmen: whether the person was an Unternehmer before this start (another
    /// self-employed activity); asked before a Voranmeldungszeitraum is proposed.
    #[serde(default)]
    pub already_unternehmer: Option<bool>,
    // Internal: catalog vw-gruend-020; kb verwaltung/gruendung-einzelunternehmen.md.
    /// Einzelunternehmen of someone who was an Unternehmer before: the Umsatzsteuer of the previous
    /// year for all Betriebe together, per its Umsatzsteuererklärung. The proposal follows it, never
    /// `voraussichtliche_steuer`; asked while missing.
    #[serde(default)]
    pub previous_year_vat: Option<Betrag>,
    /// The day the earlier activity began: begun in the previous year, this year is still monthly.
    #[serde(default)]
    pub earlier_activity_start: Option<NaiveDate>,
    /// The notice of the Finanzamt on the Voranmeldungszeitraum; it prevails over the proposal.
    #[serde(default)]
    pub finanzamt_notice: Option<FinanzamtNotice>,
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "FinanzamtVazNotice")]
#[serde(deny_unknown_fields)]
pub struct FinanzamtNotice {
    pub voranmeldungszeitraum: Voranmeldungszeitraum,
    pub received_on: NaiveDate,
}

/// The Voranmeldungszeitraum the rule gives a new company, for the person to confirm; it is never
/// set silently (the confirmation is `master_data.set_from` from the day of the start).
#[derive(Serialize, schemars::JsonSchema)]
pub struct VazVorschlag {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// None while the planning figure it depends on is missing.
    #[serde(rename = "proposal")]
    pub vorschlag: Option<Voranmeldungszeitraum>,
    #[serde(rename = "reason")]
    pub grund: String,
    /// The period in the master data from a day of the year of the start, once confirmed.
    pub bestaetigt: Option<Voranmeldungszeitraum>,
    /// The proposal for the year after the start (§ 18 Abs. 2 Satz 4 and 5 UStG), where it follows.
    pub next_year: Option<Voranmeldungszeitraum>,
    /// The question asked first: how the activity began (start_kind).
    pub question: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "Gruendungscheckliste")]
pub struct Checkliste {
    /// Whether the Mandant is in Gründung.
    pub in_gruendung: bool,
    pub tage: Tage,
    #[serde(rename = "steps")]
    pub schritte: Vec<Schritt>,
    /// How the month of the notification is counted.
    pub methode: String,
    pub voranmeldungszeitraum: Option<VazVorschlag>,
}

async fn schreiben(ctx: &mut Ctx, schluessel: &str, wert: Option<Value>) -> Result<(), Error> {
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    sqlx::query(
        "insert into pflicht_angabe (mandant_id, id, schluessel, wert, actor, am) values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(schluessel)
    .bind(wert)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// A natural person founding an Einzelunternehmen: the activity the person stated for the Betrieb
/// (betrieb.create taetigkeitsart; Gewerbe when not stated). None for a company.
pub async fn einzelunternehmen(ctx: &mut Ctx) -> Result<Option<crate::elsterfse::Activity>, Error> {
    use crate::elsterfse::Activity;
    let (art, taetigkeit): (String, Option<String>) = sqlx::query_as(
        "select m.mandantenart, (select b.taetigkeitsart from betrieb b order by b.haupt desc, b.angelegt_am limit 1) from mandant m",
    )
    .fetch_one(ctx.db())
    .await?;
    Ok((art == "natuerliche_person").then_some(match taetigkeit.as_deref() {
        Some("freiberuflich") => Activity::FreierBeruf,
        _ => Activity::Gewerbe,
    }))
}

/// The earliest of the recorded days of the founding, if a Gründung is recorded.
pub async fn erster_tag(ctx: &mut Ctx) -> Result<Option<NaiveDate>, Error> {
    let wert: Option<Option<Value>> =
        sqlx::query_scalar("select wert from pflicht_angabe where schluessel = 'gruendung' order by nr desc limit 1")
            .fetch_optional(ctx.db())
            .await?;
    let tage: Option<Tage> = wert.flatten().and_then(|v| serde_json::from_value(v).ok());
    Ok(tage.and_then(|t| [t.beurkundung, t.eintragung, t.beginn].into_iter().flatten().min()))
}

pub async fn checkliste(ctx: &mut Ctx) -> Result<Checkliste, Error> {
    let wert: Option<Option<Value>> =
        sqlx::query_scalar("select wert from pflicht_angabe where schluessel = 'gruendung' order by nr desc limit 1")
            .fetch_optional(ctx.db())
            .await?;
    let tage: Option<Tage> = wert.flatten().and_then(|v| serde_json::from_value(v).ok());
    let sp = ctx.sprache;
    let Some(tage) = tage else {
        return Ok(Checkliste {
            in_gruendung: false,
            tage: Tage::default(),
            schritte: vec![],
            methode: String::new(),
            voranmeldungszeitraum: None,
        });
    };
    let tag = [tage.beurkundung, tage.eintragung, tage.beginn]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(ctx.heute());
    let w = crate::kalender::werte(ctx, "pflichten", tag).await?;
    let g = p::Gruendung {
        beurkundung: tage.beurkundung,
        eintragung: tage.eintragung,
        beginn: tage.beginn,
        personal: tage.erste_einstellung.is_some(),
        gewerbeanzeige: tage.gewerbeanzeige_am,
        einzelunternehmen: einzelunternehmen(ctx).await?,
    };
    // Past weekends only: never later than the day with the holidays.
    let mut schritte = p::checkliste(&w, &g, |d| fristen::verschieben(d, None).0, ctx.sprache);
    schritte.extend(p::betriebsnummer(tage.erste_einstellung, ctx.sprache));
    // The Fragebogen is done with its Einreichung filed.
    let eingereicht: Option<NaiveDate> = sqlx::query_scalar(
        "select (s.daten->>'am')::date from einreichung e join einreichung_schritt s on s.einreichung_id = e.id
          where e.art = 'fragebogen' and s.art = 'eingereicht' order by s.nr desc limit 1",
    )
    .fetch_optional(ctx.db())
    .await?;
    if let Some(a) = schritte.iter_mut().find(|x| x.id == "anzeige") {
        a.erledigt_am = eingereicht;
    }
    // The Eröffnungsbilanz (§ 242 Abs. 1 HGB, § 5b Abs. 1 Satz 4 EStG): no Frist, the statute names
    // none (kb verwaltung/gruendung-steuerliche-erfassung.md); the hint says where it stands.
    let gebucht: bool = sqlx::query_scalar(
        "select exists(select 1 from buchung b where b.erfassung ? 'eroeffnungsbilanz' and b.storno_von is null
           and not exists (select 1 from buchung s where s.storno_von = b.id))",
    )
    .fetch_one(ctx.db())
    .await?;
    // An Einzelunternehmen draws one up only when it keeps books (Gewinnermittlung 02, vw-gruend-019).
    let bilanz = g.einzelunternehmen.is_none()
        || decuma_mandant::mandant::gewinnermittlung(ctx, ctx.heute()).await?
            == Some(decuma_mandant::mandant::Gewinnermittlung::Bilanz);
    if bilanz {
        schritte.push(p::Schritt {
        id: "eroeffnungsbilanz".into(),
        aufgabe: sp
            .pick(
                "Draw up the Eröffnungsbilanz and transmit it as E-Bilanz",
                "Eröffnungsbilanz aufstellen und als E-Bilanz übermitteln",
            )
            .into(),
        datum: None,
        spaetestens: None,
        art: None,
        erledigt_am: None,
        hinweis: Some(
            if gebucht {
                sp.pick(
                    "Booked: below you find the statement and the E-Bilanz file.",
                    "Gebucht: Unten findest du die Aufstellung und die Datei der E-Bilanz.",
                )
            } else {
                sp.pick(
                    "Enter the values below: contributions paid and outstanding, founding costs. They become the first Buchung, and the E-Bilanz is made from it.",
                    "Trag unten die Werte ein: eingezahlte und ausstehende Einlagen, Gründungskosten. Daraus wird die erste Buchung, und aus ihr entsteht die E-Bilanz.",
                )
            }
            .into(),
        ),
    });
    }
    let vorschlag = match tage.beginn {
        Some(b) => Some(vaz_vorschlag(ctx, b, &tage).await?),
        None => None,
    };
    Ok(Checkliste {
        in_gruendung: true,
        voranmeldungszeitraum: vorschlag,
        tage,
        schritte,
        // An Einzelunternehmen has one day, its start; a company three (Beurkundung, Eintragung, start).
        methode: if einzelunternehmen(ctx).await?.is_some() {
            sp.pick(
                "The month for the notification and the Fragebogen is counted from the start of the activity.",
                "Die Monatsfrist für Anzeige und Fragebogen ist ab dem Beginn der Tätigkeit gerechnet.",
            )
        } else {
            sp.pick(
                "The month for the notification and the Fragebogen is counted from the earliest of the three days.",
                "Die Monatsfrist für Anzeige und Fragebogen ist ab dem frühesten der drei Tage gerechnet.",
            )
        }
        .into(),
    })
}

pub use decuma_commands::chain::Leer;

pub struct ChecklisteLesen;

impl Command for ChecklisteLesen {
    const NAME: &'static str = "formation.checklist";
    const DESCRIPTION: &'static str = "The founding checklist of a Mandant in Gründung: each step with its day or last day from the three days (Beurkundung, Eintragung, Beginn der Tätigkeit), and how the month is counted.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Checkliste;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Checkliste, Error> {
        checkliste(ctx).await
    }
}

pub struct Beginnen;

impl Command for Beginnen {
    const NAME: &'static str = "formation.start";
    const DESCRIPTION: &'static str = "Puts the Mandant in Gründung with the days known (Beurkundung, Eintragung, Beginn der Tätigkeit, first employment); called again it changes them.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Tage;
    type Output = Checkliste;
    async fn handle(t: Tage, ctx: &mut Ctx) -> Result<Checkliste, Error> {
        schreiben(ctx, "gruendung", Some(serde_json::to_value(&t).map_err(internal)?)).await?;
        checkliste(ctx).await
    }
}

pub struct Abschliessen;

impl Command for Abschliessen {
    const NAME: &'static str = "formation.complete";
    const DESCRIPTION: &'static str = "Ends the Gründung of the Mandant: the checklist is done.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Leer;
    type Output = Checkliste;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Checkliste, Error> {
        // The start of the first Geschäftsjahr outlives the Gründung it was read from.
        if let Some(b) = crate::kalender::beginn_erstes_geschaeftsjahr(ctx).await? {
            schreiben(ctx, crate::kalender::BEGINN, Some(json!(b))).await?;
        }
        schreiben(ctx, "gruendung", None).await?;
        checkliste(ctx).await
    }
}

/// The proposal of the Voranmeldungszeitraum for the year of the start (kb verwaltung/gruendung-
/// steuerliche-erfassung.md, "Erste Voranmeldungen: Regel für Neugründer"; the end of the
/// suspension is rule data).
async fn vaz_vorschlag(ctx: &mut Ctx, beginn: NaiveDate, t: &Tage) -> Result<VazVorschlag, Error> {
    let jahr = beginn.year();
    let bis = vaz::aussetzung_bis(ctx, beginn).await?;
    let sp = ctx.sprache;
    let bestaetigt: Option<Value> = sqlx::query_scalar(
        "select wert from stammdaten_stand where feld = 'voranmeldungszeitraum' and gueltig_ab <= $1
            and extract(year from gueltig_ab) = $2 order by gueltig_ab desc limit 1",
    )
    .bind(NaiveDate::from_ymd_opt(jahr, 12, 31).unwrap_or(beginn))
    .bind(jahr as f64)
    .fetch_optional(ctx.db())
    .await?;
    let bestaetigt = bestaetigt.and_then(|v| serde_json::from_value(v).ok());
    let entscheidet = sp.pick(
        " The notice of the Finanzamt decides; confirm the period from the day of the start.",
        " Maßgeblich ist die Mitteilung des Finanzamts; bestätige den Zeitraum ab dem Tag des Beginns.",
    );
    let notiz = t
        .finanzamt_notice
        .as_ref()
        .map(|n| (n.voranmeldungszeitraum, n.received_on));
    let mut v = VazVorschlag {
        jahr,
        vorschlag: None,
        grund: String::new(),
        bestaetigt,
        next_year: None,
        question: None,
    };
    // An Einzelunternehmen starts new, by a takeover or a relocation (no Vorratsgesellschaft or
    // Firmenmantel); a company starts new or as one of those two (kb verwaltung/gruendung-einzelunternehmen.md).
    let eu = einzelunternehmen(ctx).await?.is_some();
    let (art, vorher) = match (eu, t.start_kind) {
        (true, Some(vaz::StartKind::Vorratsgesellschaft | vaz::StartKind::Firmenmantel)) => (None, None),
        (true, k) => (k, t.already_unternehmer),
        (false, Some(vaz::StartKind::Takeover | vaz::StartKind::Relocation)) => (None, Some(false)),
        (false, k) => (k, Some(false)),
    };
    let st = vaz::Steuern {
        voraussichtlich: t.voraussichtliche_steuer,
        vorjahr: t.previous_year_vat,
        fruehere_taetigkeit: t.earlier_activity_start,
    };
    match vaz::gruendung_vorschlag(art, vorher, beginn, jahr, st, bis, notiz) {
        Err((en, de)) => {
            v.question = Some(sp.pick(&en, &de).to_string());
            v.grund = v.question.clone().unwrap_or_default();
        }
        Ok(Some((p, en, de))) => {
            v.vorschlag = Some(p);
            let schaetzung = if jahr <= bis && art == Some(vaz::StartKind::New) && notiz.is_none() {
                sp.pick(
                    " The expected tax is your estimate; it depends on your case.",
                    " Die voraussichtliche Steuer ist deine Schätzung; das hängt von deinem Fall ab.",
                )
            } else {
                ""
            };
            v.grund = format!("{}{schaetzung}{entscheidet}", sp.pick(&en, &de));
            // The next year follows from the start alone (Satz 4 from 2027, Satz 5); with a notice it is
            // the Finanzamt's again.
            if notiz.is_none() {
                v.next_year =
                    vaz::gruendung_vorschlag(art, vorher, beginn, jahr + 1, vaz::Steuern::default(), bis, None)
                        .ok()
                        .flatten()
                        .map(|x| x.0);
            }
        }
        Ok(None) => {
            v.grund = sp
                .pick(
                    "In the year of the start the expected Umsatzsteuer of the year decides: give your estimate (voraussichtliche_steuer).",
                    "Im Jahr des Beginns entscheidet die voraussichtliche Umsatzsteuer des Jahres: gib deine Schätzung an.",
                )
                .to_string();
        }
    }
    Ok(v)
}

// ---------- Fragebogen zur steuerlichen Erfassung ----------

#[derive(Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FragebogenPayload {
    /// Art and extent of the business, in a few words.
    #[serde(default)]
    pub taetigkeit: String,
    /// Planning figures of the founders (estimates): Gesamtumsatz in the year of the start and the
    /// year after, the expected Zahllast (negative: Überschuss), employees including the
    /// Geschäftsführer, the expected Lohnsteuer of the year.
    #[serde(default)]
    pub umsatz_gruendungsjahr: Option<Betrag>,
    #[serde(default)]
    pub umsatz_folgejahr: Option<Betrag>,
    #[serde(default)]
    pub zahllast: Option<Betrag>,
    #[serde(default)]
    #[serde(rename = "employee")]
    pub arbeitnehmer: Option<u32>,
    #[serde(default)]
    pub lohnsteuer: Option<Betrag>,
    /// The Bankkonto for the Bankverbindung; default the only one.
    #[serde(default)]
    #[serde(rename = "bank_account_id")]
    pub bankkonto_id: Option<Uuid>,
    /// Whether to tick the request for the Umsatzsteuer-Identifikationsnummer; never preset.
    #[serde(default)]
    pub ust_idnr_beantragen: Option<bool>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "FragebogenAbschnitt")]
pub struct Abschnitt {
    #[serde(rename = "title")]
    pub titel: String,
    /// Label to value; an empty value is entered by the person in the portal.
    pub felder: Vec<(String, String)>,
}

/// A choice of the Fragebogen with both ways and their consequences; never preselected.
#[derive(Serialize, schemars::JsonSchema)]
pub struct Wahl {
    #[serde(rename = "question")]
    pub frage: String,
    /// (way, consequence).
    pub wege: Vec<(String, String)>,
    /// The answer in the master data, if the person gave one.
    #[serde(rename = "selected")]
    pub gewaehlt: Option<String>,
    /// Where the answer is recorded (a Command).
    pub antwort_ueber: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Fragebogen {
    pub einreichung: einreichung::Einreichung,
    pub formularname: String,
    pub version: String,
    pub abgerufen_am: String,
    pub abschnitte: Vec<Abschnitt>,
    /// Sections this preparation does not hold; the person finds them in the portal.
    pub nicht_enthalten: Vec<String>,
    pub wahlen: Vec<Wahl>,
    #[serde(rename = "notices")]
    pub hinweise: Vec<String>,
}

fn eur(b: Option<Betrag>) -> String {
    b.map(|b| Sprache::De.eur(b)).unwrap_or_default()
}

const FRAGEBOGEN: &str = "fragebogen_kapitalgesellschaft";

/// The Fragebogen prepared from the master data and the planning figures, in the sections the
/// catalogue lists for the form version (rule data `verwaltung gruendung`); a section the code
/// has no data for stays empty, to be filled in the portal.
pub async fn fragebogen(ctx: &mut Ctx, p: FragebogenPayload) -> Result<Fragebogen, Error> {
    let heute = ctx.heute();
    let katalog = crate::kalender::werte(ctx, "gruendung", heute).await?;
    let c = checkliste(ctx).await?;
    if !c.in_gruendung {
        return Err(validation(
            "the Fragebogen is prepared for a company in Gründung",
            "Den Fragebogen bereitet Decuma für eine Gesellschaft in Gründung vor.",
        )
        .next("Record the days of the founding first (formation.start).")
        .next_de("Erfasse zuerst die Tage der Gründung"));
    }
    let tag = c.tage.beginn.or(c.tage.beurkundung).unwrap_or(heute);
    let jahr = tag.year();
    #[allow(clippy::type_complexity)]
    let (firma, stnr, finanzamt, strasse, plz, ort): (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as("select anzeigename, steuernummer, finanzamt, strasse, plz, ort from mandant")
        .fetch_one(ctx.db())
        .await?;
    let bank: Option<String> = match p.bankkonto_id {
        Some(id) => sqlx::query_scalar("select iban from bankkonto where id = $1")
            .bind(id)
            .fetch_optional(ctx.db())
            .await?
            .ok_or_else(|| {
                Error::new(decuma_commands::Code::NotFound, "no such Bankkonto").de("Dieses Bankkonto gibt es nicht.")
            })
            .map(Some)?,
        None => {
            sqlx::query_scalar("select iban from bankkonto where geschlossen_am is null order by angelegt_am limit 1")
                .fetch_optional(ctx.db())
                .await?
        }
    };
    let stamm = <decuma_mandant::mandant::StammdatenGueltig as Command>::handle(
        decuma_mandant::mandant::Datum { datum: tag },
        ctx,
    )
    .await?;
    let stnr_lesbar = match stnr.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => elster_steuernummer(ctx, s, tag).await?.is_some(),
        None => true,
    };
    let ja = |b: bool| if b { "ja" } else { "nein" }.to_string();
    let vaz_text = |v: Voranmeldungszeitraum| match v {
        Voranmeldungszeitraum::Monat => "Kalendermonat",
        Voranmeldungszeitraum::Quartal => "Kalendervierteljahr",
        Voranmeldungszeitraum::Befreit => "befreit",
    };
    let vaz = c
        .voranmeldungszeitraum
        .as_ref()
        .and_then(|v| v.bestaetigt.or(v.vorschlag))
        .map(vaz_text)
        .unwrap_or_default();
    let anschrift = [
        strasse,
        [plz, ort].into_iter().flatten().collect::<Vec<_>>().join(" ").into(),
    ]
    .into_iter()
    .flatten()
    .filter(|x| !x.trim().is_empty())
    .collect::<Vec<_>>()
    .join(", ");
    let felder_von = |titel: &str| -> Vec<(String, String)> {
        let f = |l: &str, w: String| (l.to_string(), w);
        match titel {
            "Steuernummer, zuständiges Finanzamt" => vec![
                f(
                    "Steuernummer",
                    match &stnr {
                        None => "Neue Steuernummer beantragen".into(),
                        // A number that is no Steuernummer the Finanzamt issued is not shown as one;
                        // the person enters it in the portal.
                        Some(_) if !stnr_lesbar => String::new(),
                        Some(s) => s.clone(),
                    },
                ),
                f("Finanzamt", finanzamt.clone().unwrap_or_default()),
            ],
            "Art des ausgeübten Gewerbes oder der Tätigkeit" => vec![f("Tätigkeit", p.taetigkeit.trim().into())],
            "Betriebstätten" => vec![f("Anschrift", anschrift.clone())],
            "Bankverbindung" => vec![
                f("IBAN", bank.clone().unwrap_or_default()),
                f("Kontoinhaber", firma.clone()),
            ],
            "Abweichendes Wirtschaftsjahr" => vec![f(
                "Abweichendes Wirtschaftsjahr",
                stamm
                    .wirtschaftsjahr_beginn_monat
                    .map(|m| ja(m != 1))
                    .unwrap_or_default(),
            )],
            "Lohnsteuer" => vec![
                f(
                    "Zahl der Arbeitnehmer (auch Geschäftsführer)",
                    p.arbeitnehmer.map(|n| n.to_string()).unwrap_or_default(),
                ),
                f(&format!("Voraussichtliche Lohnsteuer {jahr}"), eur(p.lohnsteuer)),
            ],
            "Umsatzsteuer" => vec![
                f(&format!("Gesamtumsatz {jahr}"), eur(p.umsatz_gruendungsjahr)),
                f(&format!("Gesamtumsatz {}", jahr + 1), eur(p.umsatz_folgejahr)),
                f("Voraussichtliche Zahllast oder Überschuss", eur(p.zahllast)),
                f("Voranmeldungszeitraum", vaz.into()),
                f(
                    "Kleinunternehmerregelung",
                    stamm.kleinunternehmer.map(ja).unwrap_or_default(),
                ),
                f(
                    "Soll- oder Istversteuerung",
                    match stamm.besteuerungsart {
                        Some(Besteuerungsart::Soll) => "Sollversteuerung".into(),
                        Some(Besteuerungsart::Ist) => "Istversteuerung".into(),
                        None => String::new(),
                    },
                ),
                f(
                    "Umsatzsteuer-Identifikationsnummer beantragen",
                    p.ust_idnr_beantragen.map(ja).unwrap_or_default(),
                ),
            ],
            _ => vec![],
        }
    };
    let abschnitte: Vec<Abschnitt> = katalog
        .liste(FRAGEBOGEN, "abschnitte")
        .into_iter()
        .map(|t| Abschnitt {
            felder: felder_von(&t),
            titel: t,
        })
        .collect();
    let inhalt = Inhalt {
        felder: abschnitte
            .iter()
            .flat_map(|a| a.felder.iter().map(|(l, w)| (format!("{}: {l}", a.titel), w.clone())))
            .collect(),
        text: String::new(),
        anlagen: vec![],
    };
    let offen: Option<Uuid> = sqlx::query_scalar(
        "select e.id from einreichung e where e.art = 'fragebogen'
           and not exists (select 1 from einreichung_schritt s where s.einreichung_id = e.id and s.art = 'eingereicht')
         order by e.erstellt_am desc limit 1",
    )
    .fetch_optional(ctx.db())
    .await?;
    let id = match offen {
        Some(id) => {
            einreichung::inhalt_setzen(ctx, id, &inhalt).await?;
            id
        }
        None => einreichung::anlegen(ctx, "fragebogen", FRAGEBOGEN, json!({ "jahr": jahr }), &inhalt).await?,
    };
    crate::formularname_alt(
        ctx,
        &katalog.text(FRAGEBOGEN),
        &katalog.abgerufen(FRAGEBOGEN).unwrap_or_default(),
    );
    let sp = ctx.sprache;
    let wahlen = vec![
        Wahl {
            frage: "Kleinunternehmerregelung oder Regelbesteuerung".into(),
            wege: vec![
                (
                    "Kleinunternehmerregelung".into(),
                    "Deine Umsätze sind steuerfrei, solange der Gesamtumsatz unter der Grenze bleibt; du ziehst keine Vorsteuer ab, auch nicht aus den Gründungskosten (§ 19 UStG).".into(),
                ),
                (
                    "Regelbesteuerung".into(),
                    "Du stellst Umsatzsteuer in Rechnung und ziehst Vorsteuer ab; der Verzicht auf die Kleinunternehmerregelung bindet dich mindestens fünf Kalenderjahre (§ 19 Abs. 3 UStG).".into(),
                ),
            ],
            gewaehlt: stamm.kleinunternehmer.map(|k| {
                if k { "Kleinunternehmerregelung" } else { "Regelbesteuerung" }.into()
            }),
            antwort_ueber: "master_data.set_from (kleinunternehmer)".into(),
        },
        Wahl {
            frage: "Soll- oder Istversteuerung".into(),
            wege: vec![
                (
                    "Sollversteuerung".into(),
                    "Die Regel: Die Steuer entsteht mit Ablauf des Voranmeldungszeitraums, in dem du die Leistung ausführst (§ 13 Abs. 1 Nr. 1 a UStG).".into(),
                ),
                (
                    "Istversteuerung".into(),
                    "Nur mit Genehmigung des Finanzamts: Die Steuer entsteht erst mit dem Zahlungseingang (§ 20 UStG).".into(),
                ),
            ],
            gewaehlt: stamm.besteuerungsart.map(|b| {
                match b {
                    Besteuerungsart::Soll => "Sollversteuerung",
                    Besteuerungsart::Ist => "Istversteuerung",
                }
                .into()
            }),
            antwort_ueber: "master_data.set_from (besteuerungsart)".into(),
        },
        Wahl {
            frage: "Umsatzsteuer-Identifikationsnummer beantragen".into(),
            wege: vec![
                (
                    "Im Fragebogen ankreuzen".into(),
                    "Das Finanzamt leitet den Antrag an das Bundeszentralamt für Steuern weiter; die Nummer kommt per Post, das kann einige Wochen dauern.".into(),
                ),
                (
                    "Später beantragen".into(),
                    "Du beantragst sie beim Bundeszentralamt für Steuern, sobald du sie brauchst, etwa für Leistungen an Unternehmer in anderen EU-Staaten (§ 27a UStG).".into(),
                ),
            ],
            gewaehlt: p.ust_idnr_beantragen.map(|b| {
                if b { "Im Fragebogen ankreuzen" } else { "Später beantragen" }.into()
            }),
            antwort_ueber: "formation.prepare_fragebogen (ust_idnr_beantragen)".into(),
        },
    ];
    Ok(Fragebogen {
        einreichung: einreichung::laden(ctx, id).await?,
        formularname: katalog.text(FRAGEBOGEN),
        version: katalog.feld(FRAGEBOGEN, "version").unwrap_or_default(),
        abgerufen_am: katalog.abgerufen(FRAGEBOGEN).unwrap_or_default(),
        abschnitte,
        nicht_enthalten: katalog.liste(FRAGEBOGEN, "nicht_enthalten"),
        wahlen,
        hinweise: vec![
            crate::elsterfse::abgabe(sp).into(),
            sp.pick(
                "The planning figures are your estimates; they decide the Voranmeldungszeitraum and the Vorauszahlungen. That depends on your case.",
                "Die Planzahlen sind deine Schätzungen; nach ihnen richten sich Voranmeldungszeitraum und Vorauszahlungen. Das hängt von deinem Fall ab.",
            )
            .into(),
            sp.pick(
                "The sections not listed here you find in the portal.",
                "Die hier nicht aufgeführten Angaben findest du im Portal.",
            )
            .into(),
        ],
    })
}

pub struct FragebogenVorbereiten;

impl Command for FragebogenVorbereiten {
    const NAME: &'static str = "formation.prepare_fragebogen";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::Einreichung);
    const DESCRIPTION: &'static str = "Prepares the Fragebogen zur steuerlichen Erfassung of a company in Gründung as an Einreichung: the sections of the form version from the master data and the founders' planning figures, the choices with both ways (never preselected), and the sections left to the portal. Called again it updates the content until it is filed.";
    type Payload = FragebogenPayload;
    type Output = Fragebogen;
    async fn handle(p: FragebogenPayload, ctx: &mut Ctx) -> Result<Fragebogen, Error> {
        fragebogen(ctx, p).await
    }
}

// ---------- Fragebogen as the ELSTER data set (#198) ----------

/// The answers of the person beyond the master data (all optional; what is missing comes back as a
/// question). Choices are taken only from here or from the master data, never preset.
#[derive(Default, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "FragebogenFilePayload")]
#[serde(deny_unknown_fields)]
pub struct FilePayload {
    #[serde(default)]
    pub taetigkeit: String,
    /// The Finanzamt the person chose (four digits); default the Bundesfinanzamtsnummer of the master data.
    #[serde(default)]
    pub finanzamt: Option<String>,
    /// There is no Steuernummer yet: the Fragebogen asks for a new one (Neuaufnahme).
    #[serde(default)]
    pub no_steuernummer_confirmed: bool,
    #[serde(default)]
    pub umsatz_gruendungsjahr: Option<Betrag>,
    #[serde(default)]
    pub umsatz_folgejahr: Option<Betrag>,
    /// Expected Zahllast of the year of the start; negative: Überschuss.
    #[serde(default)]
    pub zahllast: Option<Betrag>,
    /// KapG: expected Gewinn; Einzelunternehmen: expected Einkünfte of the activity.
    #[serde(default)]
    pub profit_start_year: Option<Betrag>,
    #[serde(default)]
    pub profit_next_year: Option<Betrag>,
    #[serde(default)]
    #[serde(rename = "employee")]
    pub arbeitnehmer: Option<u32>,
    #[serde(default)]
    pub lohnsteuer: Option<Betrag>,
    #[serde(default)]
    pub ust_idnr_beantragen: Option<bool>,
    /// Default the answer in the master data (kleinunternehmer).
    #[serde(default)]
    pub kleinunternehmer: Option<crate::elsterfse::Kleinunternehmer>,
    /// Default Soll from the master data; Ist needs its reason here.
    #[serde(default)]
    pub besteuerung: Option<crate::elsterfse::Besteuerung>,
    #[serde(default)]
    pub eingezahlt: Option<Betrag>,
    #[serde(default)]
    pub treuhand: Option<bool>,
    #[serde(default)]
    pub einlage: Option<crate::elsterfse::Einlage>,
    #[serde(default)]
    pub sacheinlage: Option<String>,
    /// The natural persons named in the master data (Geschäftsführer, Gesellschafter), each with
    /// first and last name as recorded together ("Anna Muster"), date of birth and address; an
    /// Einzelunternehmer gives the own entry here too.
    #[serde(default)]
    pub persons: Vec<crate::elsterfse::Person>,
    /// Einzelunternehmen: the Religionsschlüssel of the official list (11: not kirchensteuerpflichtig).
    #[serde(default)]
    pub religion: Option<String>,
    /// Einzelunternehmen: default the kind of activity of the Betrieb.
    #[serde(default)]
    pub activity: Option<crate::elsterfse::Activity>,
    #[serde(default)]
    pub gewinnermittlung: Option<crate::elsterfse::Gewinnermittlung>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "FragebogenDatei")]
pub struct FragebogenFile {
    pub datenart: crate::elsterfse::Datenart,
    pub version: String,
    /// What the person still has to answer; while one is open there is no file.
    pub questions: Vec<crate::elsterfse::Question>,
    /// `fragebogen-<datenart>.xml`: the data set for a transmission through the ELSTER interface
    /// with the installation's own Hersteller-ID, and a record to check; Mein ELSTER takes no such
    /// file. Decuma does not transmit it.
    pub file_name: Option<String>,
    pub media_type: String,
    pub content: Option<String>,
    /// SHA-256 of the content, hex.
    pub sha256: Option<String>,
    /// An Eröffnungsbilanz is due (KapG, or Betriebsvermögensvergleich).
    pub eroeffnungsbilanz: bool,
    /// How the person hands the Fragebogen in: typed into the form in Mein ELSTER (vw-gruend-018).
    pub next_step: String,
}

fn adresse(strasse: Option<String>, plz: Option<String>, ort: Option<String>) -> Option<crate::elsterfse::Address> {
    Some(crate::elsterfse::Address {
        street: strasse.filter(|x| !x.trim().is_empty())?,
        postcode: plz.filter(|x| !x.trim().is_empty())?,
        city: ort.filter(|x| !x.trim().is_empty())?,
    })
}

/// "Musterweg 1, 12345 Musterstadt" as recorded for a Gesellschafter.
fn adresse_text(s: &str) -> Option<crate::elsterfse::Address> {
    let (str_, rest) = s.rsplit_once(',')?;
    let (plz, ort) = rest.trim().split_once(' ')?;
    adresse(Some(str_.trim().into()), Some(plz.into()), Some(ort.trim().into()))
}

fn name_gleich(a: &str, p: &crate::elsterfse::Person) -> bool {
    let norm = |x: &str| x.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    norm(a) == norm(&format!("{} {}", p.first_name, p.last_name))
}

pub async fn fragebogen_datei(ctx: &mut Ctx, p: FilePayload) -> Result<FragebogenFile, Error> {
    use crate::elsterfse::{self as fse, Datenart, Question};
    let heute = ctx.heute();
    let c = checkliste(ctx).await?;
    if !c.in_gruendung {
        return Err(validation(
            "the Fragebogen is prepared for a business in Gründung",
            "Den Fragebogen bereitet Decuma für ein Unternehmen in Gründung vor.",
        )
        .next("Record the days of the founding first (formation.start).")
        .next_de("Erfasse zuerst die Tage der Gründung"));
    }
    let katalog = crate::kalender::werte(ctx, "gruendung", heute).await?;
    let version = katalog.feld("fragebogen_datensatz", "version").unwrap_or_default();
    if version != fse::VERSION {
        return Err(validation(
            "the data set of the Fragebogen is written in version 202401 only",
            "Den Datensatz des Fragebogens schreibt Decuma nur in der Version 202401.",
        ));
    }
    let tag = c.tage.beginn.or(c.tage.beurkundung).unwrap_or(heute);
    #[allow(clippy::type_complexity)]
    let (firma, stnr, strasse, plz, ort, rechtsform): (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as("select anzeigename, steuernummer, strasse, plz, ort, rechtsform from mandant")
        .fetch_one(ctx.db())
        .await?;
    let eun = einzelunternehmen(ctx).await?;
    let datenart = if eun.is_some() { Datenart::EUn } else { Datenart::KapG };
    let rechtsform = match (datenart, rechtsform.as_deref()) {
        (Datenart::EUn, _) => None,
        (_, Some("gmbh")) => Some(fse::Rechtsform::Gmbh),
        (_, Some("ug")) => Some(fse::Rechtsform::Ug),
        _ => {
            return Err(conflict(
                "the data set of the Fragebogen is written for a GmbH, a UG or an Einzelunternehmen",
                "Den Datensatz des Fragebogens schreibt Decuma für eine GmbH, eine UG oder ein Einzelunternehmen.",
                "Fill in the Fragebogen in Mein ELSTER.",
                "Fragebogen in Mein ELSTER ausfüllen",
            ));
        }
    };
    let stamm = <decuma_mandant::mandant::StammdatenGueltig as Command>::handle(
        decuma_mandant::mandant::Datum { datum: tag },
        ctx,
    )
    .await?;
    let bufa: Option<Value> = sqlx::query_scalar(
        "select wert from stammdaten_stand where feld = 'bundesfinanzamtsnummer' and gueltig_ab <= $1 order by gueltig_ab desc limit 1",
    )
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    let mut extra: Vec<Question> = vec![];
    let sp = ctx.sprache;
    let person = |name: &str, extra: &mut Vec<Question>| -> fse::Person {
        p.persons
            .iter()
            .find(|x| name_gleich(name, x))
            .cloned()
            .unwrap_or_else(|| {
                extra.push(Question {
                    field: format!("persons[{name}]"),
                    question: format!(
                        "{}: {name}",
                        sp.pick(
                            "Give first name, last name, date of birth and address of",
                            "Gib Vorname, Nachname, Geburtsdatum und Anschrift an von"
                        )
                    ),
                });
                fse::Person::default()
            })
    };
    let (shareholders, stammkapital, geschaeftsfuehrer) = if datenart == Datenart::KapG {
        let st = crate::anteile::stand(ctx, tag).await?;
        let sh: Vec<fse::Shareholder> = st
            .gesellschafter
            .iter()
            .map(|g| match g.angaben.art {
                crate::anteile::Art::NatuerlichePerson => {
                    let mut pe = person(&g.angaben.name, &mut extra);
                    pe.date_of_birth = pe.date_of_birth.or(g.angaben.geburtsdatum);
                    fse::Shareholder {
                        person: Some(pe),
                        nominal: g.angaben.geschaeftsanteil,
                        ..Default::default()
                    }
                }
                crate::anteile::Art::Kapitalgesellschaft => fse::Shareholder {
                    company: Some(g.angaben.name.clone()),
                    company_address: adresse_text(&g.angaben.anschrift),
                    nominal: g.angaben.geschaeftsanteil,
                    ..Default::default()
                },
            })
            .collect();
        let gf: Vec<String> = crate::anteile::geschaeftsfuehrer(ctx, tag).await?;
        if gf.is_empty() {
            extra.push(Question {
                field: "geschaeftsfuehrer".into(),
                question: sp
                    .pick(
                        "Record the Geschäftsführer with the Gesellschaftsvertrag (gesellschaftsvertrag.record): they are the legal representatives in the Fragebogen.",
                        "Erfasse die Geschäftsführung mit dem Gesellschaftsvertrag: sie ist der gesetzliche Vertreter im Fragebogen.",
                    )
                    .into(),
            });
        }
        let gf = gf
            .iter()
            .map(|n| person(n, &mut extra))
            .filter(|x| !x.last_name.is_empty())
            .collect();
        let kapital = (!st.stammkapital.is_zero()).then_some(st.stammkapital);
        (sh, kapital, gf)
    } else {
        (vec![], None, vec![])
    };
    let owner = match datenart {
        Datenart::EUn => {
            let o = p.persons.first().cloned();
            if o.is_none() {
                extra.push(Question {
                    field: "persons".into(),
                    question: sp
                        .pick(
                            "Give your first name, last name and date of birth.",
                            "Gib deinen Vornamen, Nachnamen und dein Geburtsdatum an.",
                        )
                        .into(),
                });
            }
            o
        }
        Datenart::KapG => None,
    };
    // The 13-digit ELSTER form; a number that cannot be read stays as it is and is asked for
    // (questions: steuernummer).
    let steuernummer = match stnr.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        None => None,
        Some(s) => Some(elster_steuernummer(ctx, &s, tag).await?.unwrap_or(s)),
    };
    let d = fse::Data {
        datenart,
        finanzamt: p
            .finanzamt
            .clone()
            .or_else(|| bufa.as_ref().and_then(Value::as_str).map(String::from)),
        no_steuernummer_confirmed: steuernummer.is_none() && p.no_steuernummer_confirmed,
        steuernummer,
        name: if datenart == Datenart::KapG {
            firma
        } else {
            String::new()
        },
        address: owner
            .as_ref()
            .and_then(|o| o.address.clone())
            .or_else(|| adresse(strasse, plz, ort)),
        taetigkeit: p.taetigkeit.clone(),
        start: c.tage.beginn,
        rechtsform,
        gesellschaftsvertrag: c.tage.beurkundung,
        stammkapital,
        eingezahlt: p.eingezahlt,
        shareholders,
        treuhand: p.treuhand,
        einlage: p.einlage,
        sacheinlage: p.sacheinlage.clone(),
        geschaeftsfuehrer,
        owner,
        religion: p.religion.clone(),
        activity: p.activity.or(eun),
        gewinnermittlung: p.gewinnermittlung,
        profit_start_year: p.profit_start_year,
        profit_next_year: p.profit_next_year,
        turnover_start_year: p.umsatz_gruendungsjahr,
        turnover_next_year: p.umsatz_folgejahr,
        kleinunternehmer: p.kleinunternehmer.or(stamm.kleinunternehmer.map(|k| {
            if k {
                fse::Kleinunternehmer::Applies
            } else {
                fse::Kleinunternehmer::Waived
            }
        })),
        besteuerung: p.besteuerung.or(match stamm.besteuerungsart {
            Some(Besteuerungsart::Soll) => Some(fse::Besteuerung::Soll),
            _ => None,
        }),
        zahllast: p.zahllast,
        ust_idnr_request: p.ust_idnr_beantragen,
        employees: p.arbeitnehmer,
        payroll_start: c.tage.erste_einstellung,
        lohnsteuer: p.lohnsteuer,
    };
    let grenze = decuma_buchhaltung::regeln::version(ctx, "grenze", "buchfuehrungspflicht", tag)
        .await
        .map_err(|_| Error::new(decuma_commands::Code::Internal, "rule data grenze buchfuehrungspflicht"))?;
    let g = |k: &str| -> Betrag {
        grenze
            .inhalt
            .iter()
            .find(|e| e["schluessel"] == k)
            .and_then(|e| e["betrag"].as_str())
            .and_then(|b| b.parse().ok())
            .unwrap_or_default()
    };
    let limits = fse::Limits {
        gesamtumsatz: g("gesamtumsatz"),
        gewinn: g("gewinn"),
    };
    // One question per person; while a person is asked for, the person-shaped questions of the
    // writer (shareholders[i], geschaeftsfuehrer) say the same.
    let mut questions: Vec<Question> = vec![];
    for q in extra {
        if !questions.iter().any(|x| x.field == q.field) {
            questions.push(q);
        }
    }
    let personen_offen = questions.iter().any(|q| q.field.starts_with("persons"));
    // A field asked above is not asked a second time by the writer (Geschäftsführung).
    let gefragt: Vec<String> = questions.iter().map(|q| q.field.clone()).collect();
    questions.extend(fse::questions(&d, limits, sp).into_iter().filter(|q| {
        !gefragt.contains(&q.field)
            && !(personen_offen && (q.field.starts_with("shareholders[") || q.field == "geschaeftsfuehrer"))
    }));
    let mut out = FragebogenFile {
        datenart,
        version,
        questions,
        file_name: None,
        media_type: "application/xml".into(),
        content: None,
        sha256: None,
        eroeffnungsbilanz: fse::eroeffnungsbilanz(&d),
        next_step: fse::abgabe(sp).into(),
    };
    if !out.questions.is_empty() {
        return Ok(out);
    }
    // The installation's Hersteller-ID (ERiC Entwicklerhandbuch 6.5.3: one's own, also for tests)
    // and, for a test case, the Testmerker.
    let hersteller = std::env::var("DECUMA_ELSTER_HERSTELLER_ID")
        .ok()
        .filter(|h| h.len() == 5 && h.bytes().all(|b| b.is_ascii_digit()));
    let Some(hersteller) = hersteller else {
        return Err(conflict(
            "this installation has no ELSTER Hersteller-ID: the data set needs one",
            "Diese Installation hat keine ELSTER-Hersteller-ID; der Datensatz braucht eine.",
            "Set DECUMA_ELSTER_HERSTELLER_ID (five digits) for the installation, or fill in the Fragebogen in Mein ELSTER with the values shown.",
            "Hersteller-ID der Installation setzen oder den Fragebogen in Mein ELSTER mit den angezeigten Werten ausfüllen",
        ));
    };
    let testmerker = std::env::var("DECUMA_ELSTER_TESTMERKER").ok();
    let xml = fse::xml(
        &d,
        &fse::Envelope {
            hersteller_id: &hersteller,
            testmerker: testmerker.as_deref(),
        },
    );
    out.sha256 = Some(hex::encode(<sha2::Sha256 as sha2::Digest>::digest(xml.as_bytes())));
    out.file_name = Some(format!(
        "fragebogen-{}.xml",
        if datenart == Datenart::KapG { "kapg" } else { "eun" }
    ));
    out.content = Some(xml);
    Ok(out)
}

/// The Steuernummer in the 13-digit ELSTER form from the Bescheid's way and the Land of the
/// Finanzamt (as the E-Bilanz reads it), or with the Bundesfinanzamtsnummer; none when it cannot be
/// read.
async fn elster_steuernummer(ctx: &mut Ctx, s: &str, tag: NaiveDate) -> Result<Option<String>, Error> {
    let feld = |f: &'static str| {
        sqlx::query_scalar::<_, Value>(
            "select wert from stammdaten_stand where feld = $1 and gueltig_ab <= $2 order by gueltig_ab desc limit 1",
        )
        .bind(f)
        .bind(tag)
    };
    let land: Option<Value> = feld("finanzamt_land").fetch_optional(ctx.db()).await?;
    let bufa: Option<Value> = feld("bundesfinanzamtsnummer").fetch_optional(ctx.db()).await?;
    let regeln = decuma_buchhaltung::regeln::version(ctx, "verwaltung", "steuernummer", tag).await?;
    let fa = decuma_mandant::steuernummer::finanzaemter(ctx).await?;
    Ok(decuma_mandant::steuernummer::elster(
        s,
        land.as_ref().and_then(Value::as_str),
        bufa.as_ref().and_then(Value::as_str),
        &decuma_mandant::steuernummer::regeln(&regeln.inhalt),
        &fa,
    )
    .ok())
}

pub struct FragebogenDatei;

impl Command for FragebogenDatei {
    const NAME: &'static str = "formation.fragebogen_file";
    const KIND: Kind = Kind::Query;
    const DESCRIPTION: &'static str = "The Fragebogen zur steuerlichen Erfassung of a GmbH, UG or Einzelunternehmen in Gründung as the official ELSTER data set (ElsterFSE, version 202401) from the master data and the person's answers: either the questions still open (choices are never preset) or the XML file, for a transmission through the ELSTER interface with the installation's own Hersteller-ID and as a record to check; Mein ELSTER takes no such file, the person types the values of formation.prepare_fragebogen into the form there. Decuma does not transmit it.";
    type Payload = FilePayload;
    type Output = FragebogenFile;
    async fn handle(p: FilePayload, ctx: &mut Ctx) -> Result<FragebogenFile, Error> {
        fragebogen_datei(ctx, p).await
    }
}

// ---------- Eröffnungsbilanz ----------

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EroeffnungZeile {
    pub konto: String,
    #[serde(rename = "side", alias = "seite")]
    pub seite: Seite,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EroeffnungPayload {
    /// The day of the Eröffnungsbilanz; which day it is depends on your case.
    pub stichtag: NaiveDate,
    /// The founding document (Belegablage): the Beleg of the opening Buchung.
    pub beleg_id: Uuid,
    /// The lines the person confirmed: contributions paid and outstanding, founding costs; typed,
    /// never derived.
    #[serde(rename = "rows")]
    pub zeilen: Vec<EroeffnungZeile>,
    /// The Betrieb; default the only one.
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EroeffnungGebucht {
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
}

pub struct EroeffnungsbilanzBuchen;

impl Command for EroeffnungsbilanzBuchen {
    const NAME: &'static str = "eroeffnungsbilanz.post";
    const DESCRIPTION: &'static str = "Posts the Eröffnungsbilanz of a Betrieb as its first Buchung from lines the person confirms (§ 242 Abs. 1 HGB), with the founding document as Beleg; it must balance and exists once per Betrieb.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    /// Books the open case of the founding document.
    const BOOKS_BELEGE: bool = true;
    type Payload = EroeffnungPayload;
    type Output = EroeffnungGebucht;
    async fn handle(p: EroeffnungPayload, ctx: &mut Ctx) -> Result<EroeffnungGebucht, Error> {
        ctx.check_books_belege();
        let betrieb = decuma_buchhaltung::betrieb(ctx, p.betrieb_id).await?;
        let schon: bool = sqlx::query_scalar(
            "select exists(select 1 from buchung b where b.betrieb_id = $1 and b.erfassung ? 'eroeffnungsbilanz'
               and b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id))",
        )
        .bind(betrieb)
        .fetch_one(ctx.db())
        .await?;
        if schon {
            return Err(conflict(
                "the Eröffnungsbilanz of this Betrieb is booked already",
                "Die Eröffnungsbilanz dieses Betriebs ist schon gebucht.",
                "Correct it with a Storno of the opening Buchung and book it again.",
                "Zum Korrigieren die Eröffnungsbuchung stornieren und neu buchen",
            ));
        }
        let plan = journal::plan(ctx, betrieb, p.stichtag, true).await?;
        let zeilen = p
            .zeilen
            .iter()
            .map(|z| crate::ausschuettungen::zeile(&z.konto, z.seite, z.betrag))
            .collect();
        let vorgang = journal::offener_vorgang(ctx, &[p.beleg_id]).await?;
        let (buchung_id, nummer) = journal::buchen(
            ctx,
            &plan,
            Neu {
                betrieb,
                datum: p.stichtag,
                text: "Eröffnungsbilanz".into(),
                zeilen,
                belege: vec![p.beleg_id],
                vorgang,
                storno_von: None,
                korrektur_von: None,
                erfassung: Some(json!({ "eroeffnungsbilanz": true })),
            },
        )
        .await?;
        if let Some(v) = vorgang {
            decuma_buchhaltung::eingang::als_gebucht(ctx, v).await?;
        }
        Ok(EroeffnungGebucht { buchung_id, nummer })
    }
}
