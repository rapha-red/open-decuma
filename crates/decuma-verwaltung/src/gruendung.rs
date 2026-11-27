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
    let vorschlag = match tage.beginn {
        Some(b) => Some(vaz_vorschlag(ctx, b, &tage).await?),
        None => None,
    };
    Ok(Checkliste {
        in_gruendung: true,
        voranmeldungszeitraum: vorschlag,
        tage,
        schritte,
        methode: sp
            .pick(
                "The month for the notification and the Fragebogen is counted from the earliest of the three days.",
                "Die Monatsfrist für Anzeige und Fragebogen ist ab dem frühesten der drei Tage gerechnet.",
            )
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
    match vaz::gruendung_vorschlag(t.start_kind, beginn, jahr, t.voraussichtliche_steuer, bis, notiz) {
        Err((en, de)) => {
            v.question = Some(sp.pick(&en, &de).to_string());
            v.grund = v.question.clone().unwrap_or_default();
        }
        Ok(Some((p, en, de))) => {
            v.vorschlag = Some(p);
            let schaetzung = if jahr <= bis && t.start_kind == Some(vaz::StartKind::New) && notiz.is_none() {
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
                v.next_year = vaz::gruendung_vorschlag(t.start_kind, beginn, jahr + 1, None, bis, None)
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
                    stnr.clone().unwrap_or_else(|| "Neue Steuernummer beantragen".into()),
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

// ---------- Eröffnungsbilanz ----------

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EroeffnungZeile {
    pub konto: String,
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
    type Payload = EroeffnungPayload;
    type Output = EroeffnungGebucht;
    async fn handle(p: EroeffnungPayload, ctx: &mut Ctx) -> Result<EroeffnungGebucht, Error> {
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
