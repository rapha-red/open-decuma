//! Around the Jahresabschluss and the further duties (Verwaltung 1, blocks 5 and 7) with the
//! database: the Feststellung and the Offenlegung of a business year in their order with their
//! Fristen and the Ordnungsgeld that follows a missed Offenlegung, and the calendar of further
//! duties with its answers and "betrifft mich nicht". Both bring their days into `fristen.liste`.
//! kb verwaltung/offenlegung-feststellung-transparenzregister.md, kb verwaltung/weitere-pflichten-kalender.md.

use chrono::{Datelike, Months, NaiveDate};
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::offenlegung::{self as o, Abschlussfristen, Umfang};
use crate::pflichten::{self as p, Fakten};
use crate::zahlung::Werte;
use crate::{conflict, internal, validation};

async fn werte(ctx: &mut Ctx, kennung: &str, tag: NaiveDate) -> Result<Werte, Error> {
    let v: Option<Value> = sqlx::query_scalar(
        "select inhalt from regelwerk_version where art = 'verwaltung' and kennung = $1 and gueltig_ab <= $2
           and (gueltig_bis is null or gueltig_bis >= $2) order by gueltig_ab desc limit 1",
    )
    .bind(kennung)
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    v.map(|v| Werte::aus(&v)).ok_or_else(|| {
        validation(
            format!("no rule data verwaltung {kennung} for {tag}"),
            "Für diesen Tag sind keine Regeldaten geladen.",
        )
    })
}

/// The newest answer per key.
async fn angaben(ctx: &mut Ctx) -> Result<std::collections::HashMap<String, Value>, Error> {
    let rows: Vec<(String, Option<Value>)> = sqlx::query_as(
        "select distinct on (schluessel) schluessel, wert from pflicht_angabe order by schluessel, nr desc",
    )
    .fetch_all(ctx.db())
    .await?;
    Ok(rows.into_iter().filter_map(|(k, v)| Some((k, v?))).collect())
}

async fn angabe_schreiben(ctx: &mut Ctx, schluessel: &str, wert: Option<Value>) -> Result<(), Error> {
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

async fn kapitalgesellschaft(ctx: &mut Ctx) -> Result<bool, Error> {
    let art: String = sqlx::query_scalar("select mandantenart from mandant")
        .fetch_one(ctx.db())
        .await?;
    Ok(art == "juristische_person")
}

/// The Abschlussstichtag of the business year ending in `jahr`: 31.12. or, with a business year
/// starting in another month, the last day of the month before it.
async fn stichtag(ctx: &mut Ctx, jahr: i32) -> Result<NaiveDate, Error> {
    let beginn: Option<Value> = sqlx::query_scalar(
        "select wert from stammdaten_verlauf where feld = 'wirtschaftsjahr_beginn_monat' order by gueltig_ab desc limit 1",
    )
    .fetch_optional(ctx.db())
    .await?;
    let m = beginn
        .and_then(|v| v.as_u64())
        .filter(|m| (2..=12).contains(m))
        .unwrap_or(1) as u32;
    let erster = NaiveDate::from_ymd_opt(jahr, if m == 1 { 12 } else { m - 1 }, 1)
        .ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?;
    Ok(erster + Months::new(1) - chrono::Days::new(1))
}

// ---------- Feststellung and Offenlegung ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct Ordnungsgeld {
    pub mindestens: Betrag,
    pub hoechstens: Betrag,
    /// Weeks from the arrival of an Androhung to fulfil without a Festsetzung.
    pub nachfrist_wochen: u32,
    /// The reduced amounts after the six weeks (§ 335 Abs. 4 Satz 2 HGB).
    pub herabgesetzt_kleinst_hinterlegt: Betrag,
    pub herabgesetzt_klein: Betrag,
    pub herabgesetzt_uebrige: Betrag,
    pub text: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Offenlegung {
    pub jahr: i32,
    pub abschlussstichtag: NaiveDate,
    /// kleinst, klein, mittelgross, gross as the Mandant gave it; none until given.
    pub groessenklasse: Option<String>,
    pub fristen: Abschlussfristen,
    /// What is filed; none for a medium or large company (not covered).
    pub umfang: Option<Umfang>,
    pub festgestellt_am: Option<NaiveDate>,
    pub offengelegt_am: Option<NaiveDate>,
    pub hinterlegt: bool,
    pub ordnungsgeld: Ordnungsgeld,
    pub naechster_schritt: String,
}

fn ordnungsgeld_text(sp: Sprache, w: &Werte) -> String {
    let (min, max) = (w.betrag("ordnungsgeld_mindestens"), w.betrag("ordnungsgeld_hoechstens"));
    match sp {
        Sprache::De => format!(
            "Wer nicht rechtzeitig offenlegt, gegen den führt das Bundesamt für Justiz ein Ordnungsgeldverfahren durch: angedroht werden {} bis {} (§ 335 Abs. 1 HGB). Wer innerhalb von {} Wochen nach Zugang der Androhung offenlegt, vermeidet die Festsetzung, trägt aber die Kosten des Verfahrens.",
            sp.eur(min),
            sp.eur(max),
            w.ganz("nachfrist_wochen")
        ),
        Sprache::En => format!(
            "Whoever does not disclose in time faces an Ordnungsgeld procedure of the Bundesamt für Justiz: {} to {} are threatened (§ 335 Abs. 1 HGB). Disclosing within {} weeks of the Androhung avoids the Festsetzung, but the costs of the procedure remain.",
            sp.eur(min),
            sp.eur(max),
            w.ganz("nachfrist_wochen")
        ),
    }
}

pub async fn offenlegung(ctx: &mut Ctx, jahr: i32) -> Result<Offenlegung, Error> {
    let st = stichtag(ctx, jahr).await?;
    // The rule data of the days that follow the Stichtag.
    let nach = st + chrono::Days::new(1);
    let wp = werte(ctx, "pflichten", nach).await?;
    let wo = werte(ctx, "offenlegung", nach).await?;
    let a = angaben(ctx).await?;
    let klasse = a.get("groessenklasse").and_then(|v| v.as_str()).map(String::from);
    // Without a size class the Feststellung is shown at eight months (a larger company), the
    // earlier and so the safe day; the eleven months of a small one need the size class.
    let f = o::abschlussfristen(&wp, st, klasse.as_deref().unwrap_or("gross"), false);
    let schritte: Vec<(String, NaiveDate, bool)> =
        sqlx::query_as("select art, am, hinterlegt from abschluss_schritt where jahr = $1")
            .bind(jahr)
            .fetch_all(ctx.db())
            .await?;
    let am = |art: &str| schritte.iter().find(|s| s.0 == art).map(|s| s.1);
    let sp = ctx.sprache;
    let naechster_schritt = if klasse.is_none() {
        sp.pick("Give the size class of the company.", "Größenklasse angeben")
    } else if am("feststellung").is_none() {
        sp.pick("Record the Feststellungsbeschluss.", "Feststellungsbeschluss erfassen")
    } else if am("offenlegung").is_none() {
        sp.pick(
            "Disclose or deposit at the Unternehmensregister and record it.",
            "Beim Unternehmensregister einreichen und festhalten",
        )
    } else {
        sp.pick("Nothing to do for this year.", "Für dieses Jahr nichts zu tun")
    }
    .to_string();
    Ok(Offenlegung {
        jahr,
        abschlussstichtag: st,
        umfang: klasse.as_deref().and_then(o::umfang),
        groessenklasse: klasse,
        fristen: f,
        festgestellt_am: am("feststellung"),
        offengelegt_am: am("offenlegung"),
        hinterlegt: schritte.iter().any(|s| s.0 == "offenlegung" && s.2),
        ordnungsgeld: Ordnungsgeld {
            mindestens: wo.betrag("ordnungsgeld_mindestens"),
            hoechstens: wo.betrag("ordnungsgeld_hoechstens"),
            nachfrist_wochen: wo.ganz("nachfrist_wochen"),
            herabgesetzt_kleinst_hinterlegt: wo.betrag("herabgesetzt_kleinst_hinterlegt"),
            herabgesetzt_klein: wo.betrag("herabgesetzt_klein"),
            herabgesetzt_uebrige: wo.betrag("herabgesetzt_uebrige"),
            text: ordnungsgeld_text(sp, &wo),
        },
        naechster_schritt,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JahrPayload {
    /// The year in which the business year ends.
    pub jahr: i32,
}

pub struct OffenlegungLesen;

impl Command for OffenlegungLesen {
    const NAME: &'static str = "abschluss.offenlegung";
    const DESCRIPTION: &'static str = "Feststellung and Offenlegung of the business year ending in a year: the Abschlussstichtag, the size class given, the Fristen (Aufstellung, Feststellung, Offenlegung; never moved past a weekend), what is filed, the recorded days, the Ordnungsgeld after a missed Offenlegung and the next step.";
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = Offenlegung;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Offenlegung, Error> {
        offenlegung(ctx, p.jahr).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SchrittPayload {
    pub jahr: i32,
    /// The day of the Feststellungsbeschluss, or of the confirmation of the register.
    pub am: NaiveDate,
    /// The signed Beschluss, or the confirmation of the register, in the Belegablage.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
    /// Offenlegung only: deposited (Hinterlegung, § 326 Abs. 2 HGB) instead of published.
    #[serde(default)]
    pub hinterlegt: bool,
}

async fn schritt(ctx: &mut Ctx, art: &str, p: SchrittPayload) -> Result<Offenlegung, Error> {
    let o0 = offenlegung(ctx, p.jahr).await?;
    let schon = if art == "feststellung" {
        o0.festgestellt_am
    } else {
        o0.offengelegt_am
    };
    if schon.is_some() {
        return Err(conflict(
            "this step is recorded already",
            "Dieser Schritt ist schon festgehalten.",
            "Nothing to do.",
            "Nichts zu tun",
        ));
    }
    if art == "offenlegung" {
        o::offenlegung_pruefen(o0.festgestellt_am.is_some())?;
    }
    if p.hinterlegt && !(art == "offenlegung" && o0.umfang.as_ref().is_some_and(|u| u.hinterlegung_waehlbar)) {
        return Err(validation(
            "only a Kleinstkapitalgesellschaft deposits instead of publishing",
            "Hinterlegen statt veröffentlichen kann nur eine Kleinstkapitalgesellschaft.",
        ));
    }
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    sqlx::query(
        "insert into abschluss_schritt (mandant_id, id, jahr, art, am, hinterlegt, beleg_id, actor, erfasst_am)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(p.jahr)
    .bind(art)
    .bind(p.am)
    .bind(p.hinterlegt)
    .bind(p.beleg_id)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    offenlegung(ctx, p.jahr).await
}

pub struct FeststellungErfassen;

impl Command for FeststellungErfassen {
    const NAME: &'static str = "abschluss.feststellung_erfassen";
    const DESCRIPTION: &'static str = "Records the Feststellung of the Jahresabschluss of a business year with its day and the signed Beschluss. Once per year.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = SchrittPayload;
    type Output = Offenlegung;
    async fn handle(p: SchrittPayload, ctx: &mut Ctx) -> Result<Offenlegung, Error> {
        schritt(ctx, "feststellung", p).await
    }
}

pub struct OffenlegungErfassen;

impl Command for OffenlegungErfassen {
    const NAME: &'static str = "abschluss.offenlegung_erfassen";
    const DESCRIPTION: &'static str = "Records the Offenlegung (or the Hinterlegung of a Kleinstkapitalgesellschaft) of a business year with the day and the confirmation of the register. Refused before the Feststellung is recorded.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = SchrittPayload;
    type Output = Offenlegung;
    async fn handle(p: SchrittPayload, ctx: &mut Ctx) -> Result<Offenlegung, Error> {
        schritt(ctx, "offenlegung", p).await
    }
}

// ---------- the calendar of further duties ----------

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct KalenderEintrag {
    pub id: String,
    pub pflicht: String,
    pub von: Option<NaiveDate>,
    pub datum: Option<NaiveDate>,
    pub hinweis: Option<String>,
    /// The facts of the Mandant call for it.
    pub trifft_zu: bool,
    /// Set aside with this reason ("betrifft mich nicht"), or ruled out by the facts.
    pub zurueckgelegt: Option<String>,
    /// Where the duty lives when another page holds it (Feststellung, Offenlegung).
    pub verweis: Option<String>,
    pub norm: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Kalender {
    pub jahr: i32,
    pub eintraege: Vec<KalenderEintrag>,
    /// The answers the calendar and the Offenlegung read.
    pub angaben: AngabenPayload,
}

const NORM: [(&str, &str); 6] = [
    ("rundfunkbeitrag", "rundfunkbeitrag_meldefenster"),
    ("lohnnachweis", "lohnnachweis"),
    ("kuenstlersozialabgabe", "kuenstlersozialabgabe_meldung"),
    ("oss", "oss_termine"),
    ("intrastat", "intrastat_versendung"),
    ("offenlegung", "offenlegung_monate"),
];

fn nicht_grund(sp: Sprache, id: &str) -> &'static str {
    match id {
        "rundfunkbeitrag" => sp.pick("No Betriebsstätte given.", "Keine Betriebsstätte angegeben."),
        "lohnnachweis" => sp.pick(
            "No insured employees in the year before.",
            "Im Vorjahr keine versicherten Beschäftigten angegeben.",
        ),
        "kuenstlersozialabgabe" => sp.pick(
            "Fees to artists or publicists of the year before not above the limit.",
            "Entgelte an Künstler oder Publizisten im Vorjahr nicht über der Grenze.",
        ),
        "oss" => sp.pick(
            "Sales to consumers in other member states not above the threshold.",
            "Umsätze an Nichtunternehmer in anderen Mitgliedstaaten nicht über der Schwelle.",
        ),
        "intrastat" => sp.pick(
            "Trade in goods with other member states not above the thresholds.",
            "Warenverkehr mit anderen Mitgliedstaaten nicht über den Schwellen.",
        ),
        _ => sp.pick(
            "Does not apply to this Mandant.",
            "Trifft für diesen Mandanten nicht zu.",
        ),
    }
}

pub async fn kalender(ctx: &mut Ctx, jahr: i32) -> Result<Kalender, Error> {
    let jan =
        NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?;
    let w = werte(ctx, "pflichten", jan).await?;
    let a = angaben(ctx).await?;
    let ja = |k: &str| a.get(k).and_then(Value::as_bool).unwrap_or(false);
    let betrag = |k: &str| {
        a.get(k)
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Betrag>().ok())
            .unwrap_or_default()
    };
    let kg = kapitalgesellschaft(ctx).await?;
    let f = Fakten {
        versicherte_beschaeftigte_vorjahr: ja("versicherte_beschaeftigte_vorjahr"),
        kuenstler_entgelte_vorjahr: betrag("kuenstler_entgelte_vorjahr"),
        erloese_nichtunternehmer_eu: betrag("erloese_nichtunternehmer_eu"),
        versendungen_eu: betrag("versendungen_eu"),
        eingaenge_eu: betrag("eingaenge_eu"),
        kapitalgesellschaft: kg,
        klein: false,
        betriebsstaette: ja("betriebsstaette"),
    };
    let sp = ctx.sprache;
    let mut eintraege: Vec<KalenderEintrag> = p::kalender(&w, jahr, &f)
        .into_iter()
        // Feststellung and Offenlegung live on their own page, with the Stichtag of the Mandant.
        .filter(|e| e.id != "feststellung" && e.id != "offenlegung")
        .map(|e| {
            let regel = NORM.iter().find(|(i, _)| *i == e.id).map(|x| x.1).unwrap_or("");
            let zurueck = a
                .get(&format!("zurueckgelegt:{}", e.id))
                .and_then(Value::as_str)
                .map(String::from);
            KalenderEintrag {
                zurueckgelegt: zurueck.or_else(|| (!e.eintrag).then(|| nicht_grund(sp, &e.id).to_string())),
                trifft_zu: e.eintrag,
                norm: w.norm(regel).0,
                id: e.id,
                pflicht: e.pflicht,
                von: e.von,
                datum: e.datum,
                hinweis: e.hinweis,
                verweis: None,
            }
        })
        .collect();
    // Without rule data for that year (a year before the rule data) there is no entry.
    if let (true, Ok(o)) = (kg, offenlegung(ctx, jahr - 1).await) {
        for (id, pflicht, datum, am) in [
            (
                "feststellung",
                format!("Feststellung Jahresabschluss {}", jahr - 1),
                o.fristen.feststellung,
                o.festgestellt_am,
            ),
            (
                "offenlegung",
                format!("Hinterlegung oder Offenlegung {}", jahr - 1),
                o.fristen.offenlegung,
                o.offengelegt_am,
            ),
        ] {
            eintraege.push(KalenderEintrag {
                id: id.into(),
                pflicht,
                von: None,
                datum: Some(datum),
                hinweis: am.map(|d| format!("{} {}", sp.pick("recorded on", "festgehalten am"), sp.tag(d))),
                trifft_zu: true,
                zurueckgelegt: None,
                verweis: Some("#/steuern/verwaltung/abschluss".into()),
                norm: w
                    .norm(if id == "feststellung" {
                        "feststellung_monate_klein"
                    } else {
                        "offenlegung_monate"
                    })
                    .0,
            });
        }
    }
    eintraege.sort_by_key(|e| (e.zurueckgelegt.is_some(), e.datum.or(e.von).unwrap_or(NaiveDate::MAX)));
    Ok(Kalender {
        jahr,
        eintraege,
        angaben: serde_json::from_value(Value::Object(
            a.into_iter()
                .filter(|(k, _)| !k.starts_with("zurueckgelegt:"))
                .collect(),
        ))
        .map_err(internal)?,
    })
}

pub struct KalenderLesen;

impl Command for KalenderLesen {
    const NAME: &'static str = "pflichten.kalender";
    const DESCRIPTION: &'static str = "The further duties of a year (Rundfunkbeitrag, Lohnnachweis, Künstlersozialabgabe, One-Stop-Shop, Intrastat, IHK-Beitrag; Feststellung and Offenlegung linked to their page) with their days, whether the answers of the Mandant call for each, and what is set aside with its reason.";
    const KIND: Kind = Kind::Query;
    type Payload = KalenderPayload;
    type Output = Kalender;
    async fn handle(p: KalenderPayload, ctx: &mut Ctx) -> Result<Kalender, Error> {
        kalender(ctx, p.jahr).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KalenderPayload {
    pub jahr: i32,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AngabenPayload {
    #[serde(default)]
    pub betriebsstaette: Option<bool>,
    #[serde(default)]
    pub versicherte_beschaeftigte_vorjahr: Option<bool>,
    #[serde(default)]
    pub kuenstler_entgelte_vorjahr: Option<Betrag>,
    #[serde(default)]
    pub erloese_nichtunternehmer_eu: Option<Betrag>,
    #[serde(default)]
    pub versendungen_eu: Option<Betrag>,
    #[serde(default)]
    pub eingaenge_eu: Option<Betrag>,
    /// kleinst, klein, mittelgross or gross (§§ 267, 267a HGB); which one fits in a borderline case
    /// depends on your case.
    #[serde(default)]
    pub groessenklasse: Option<String>,
}

pub struct AngabenSetzen;

impl Command for AngabenSetzen {
    const NAME: &'static str = "pflichten.angaben_setzen";
    const DESCRIPTION: &'static str = "Answers the questions behind the calendar of further duties and the Offenlegung (Betriebsstätte, insured employees, fees to artists, sales and trade in goods with other member states, size class); each answer can be changed.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AngabenPayload;
    type Output = Kalender;
    async fn handle(p: AngabenPayload, ctx: &mut Ctx) -> Result<Kalender, Error> {
        if let Some(k) = &p.groessenklasse
            && !matches!(k.as_str(), "kleinst" | "klein" | "mittelgross" | "gross")
        {
            return Err(validation(
                "groessenklasse is kleinst, klein, mittelgross or gross",
                "Die Größenklasse ist kleinst, klein, mittelgross oder gross.",
            ));
        }
        let b = |x: Option<Betrag>| x.map(|b| json!(b.to_string()));
        for (k, v) in [
            ("betriebsstaette", p.betriebsstaette.map(Value::from)),
            (
                "versicherte_beschaeftigte_vorjahr",
                p.versicherte_beschaeftigte_vorjahr.map(Value::from),
            ),
            ("kuenstler_entgelte_vorjahr", b(p.kuenstler_entgelte_vorjahr)),
            ("erloese_nichtunternehmer_eu", b(p.erloese_nichtunternehmer_eu)),
            ("versendungen_eu", b(p.versendungen_eu)),
            ("eingaenge_eu", b(p.eingaenge_eu)),
            ("groessenklasse", p.groessenklasse.map(Value::from)),
        ] {
            if let Some(v) = v {
                angabe_schreiben(ctx, k, Some(v)).await?;
            }
        }
        let jahr = ctx.heute().year();
        kalender(ctx, jahr).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZuruecklegenPayload {
    /// `id` of the entry.
    pub pflicht: String,
    pub grund: String,
}

pub struct Zuruecklegen;

impl Command for Zuruecklegen {
    const NAME: &'static str = "pflicht.zuruecklegen";
    const DESCRIPTION: &'static str = "Sets a duty of the calendar aside (\"betrifft mich nicht\") with a required reason; it stays visible and can be taken up again.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ZuruecklegenPayload;
    type Output = Kalender;
    async fn handle(p: ZuruecklegenPayload, ctx: &mut Ctx) -> Result<Kalender, Error> {
        if p.grund.trim().is_empty() {
            return Err(validation(
                "give the reason why it does not concern you",
                "Gib den Grund an, warum dich das nicht betrifft.",
            )
            .next("Say why (grund).")
            .next_de("Grund angeben"));
        }
        angabe_schreiben(
            ctx,
            &format!("zurueckgelegt:{}", p.pflicht),
            Some(json!(p.grund.trim())),
        )
        .await?;
        let jahr = ctx.heute().year();
        kalender(ctx, jahr).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AufnehmenPayload {
    pub pflicht: String,
}

pub struct Aufnehmen;

impl Command for Aufnehmen {
    const NAME: &'static str = "pflicht.aufnehmen";
    const DESCRIPTION: &'static str = "Takes a duty set aside up again.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AufnehmenPayload;
    type Output = Kalender;
    async fn handle(p: AufnehmenPayload, ctx: &mut Ctx) -> Result<Kalender, Error> {
        angabe_schreiben(ctx, &format!("zurueckgelegt:{}", p.pflicht), None).await?;
        let jahr = ctx.heute().year();
        kalender(ctx, jahr).await
    }
}

// ---------- into fristen.liste ----------

fn frist(
    ctx: &Ctx,
    art: &str,
    kennung: String,
    von: NaiveDate,
    bis: NaiveDate,
    norm: (String, String),
    folge: Option<String>,
) -> fristen::Frist {
    let heute = ctx.heute();
    let lage = fristen::lage_am(heute, bis);
    fristen::Frist {
        meldungsart: art.into(),
        zeitraum: fristen::ZeitraumInfo { von, bis, kennung },
        dauerfristverlaengerung: false,
        abgabe_bis: bis,
        zahlung_bis: None,
        verschoben: vec![],
        feiertagspruefung: fristen::Feiertagspruefung::VerschiebungNichtAngewandt,
        hinweis: String::new(),
        lage,
        tage: (bis - heute).num_days(),
        folge: (lage != fristen::Lage::Offen).then_some(folge).flatten(),
        norm: norm.0,
        quelle_url: norm.1,
    }
}

/// The Fristen of this block in `fristen.liste`: Feststellung and Offenlegung until recorded (a
/// Kapitalgesellschaft), and every duty of the calendar that applies and is not set aside.
pub async fn fristen(ctx: &mut Ctx, jahr: i32) -> Result<Vec<fristen::Frist>, Error> {
    let jan = NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| internal("year"))?;
    // A year before the rule data has no such Fristen.
    let Ok(w) = werte(ctx, "pflichten", jan).await else {
        return Ok(vec![]);
    };
    let k = kalender(ctx, jahr).await?;
    let mut out = vec![];
    for e in &k.eintraege {
        let Some(bis) = e.datum.filter(|d| d.year() == jahr) else {
            continue;
        };
        if !e.trifft_zu || e.zurueckgelegt.is_some() {
            continue;
        }
        let o = match e.id.as_str() {
            "feststellung" | "offenlegung" => {
                let o = offenlegung(ctx, jahr - 1).await?;
                let erledigt = if e.id == "feststellung" {
                    o.festgestellt_am
                } else {
                    o.offengelegt_am
                };
                if erledigt.is_some() {
                    continue;
                }
                Some(o)
            }
            _ => None,
        };
        let regel = NORM
            .iter()
            .find(|(i, _)| *i == e.id)
            .map(|x| x.1)
            .unwrap_or("feststellung_monate_klein");
        let folge = o.filter(|_| e.id == "offenlegung").map(|o| o.ordnungsgeld.text);
        out.push(frist(
            ctx,
            &e.id,
            e.pflicht.clone(),
            e.von.unwrap_or(bis),
            bis,
            w.norm(regel),
            folge,
        ));
    }
    Ok(out)
}
