//! The calendar of further duties (Verwaltung 1, block 5) with its answers and "betrifft mich
//! nicht", and the Fristen of Feststellung and Offenlegung (block 7) read from the year-end, which
//! holds their single record (`jahresabschluss.record_feststellung`, `..offenlegung_vermerken`),
//! with the Ordnungsgeld that follows a missed Offenlegung. All bring their days into `frist.list`.
//! kb verwaltung/offenlegung-feststellung-transparenzregister.md, kb verwaltung/weitere-pflichten-kalender.md.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::pflichten::{self as p, Fakten, Verlauf};
use crate::zahlung::Werte;
use crate::{internal, validation};

pub(crate) async fn werte(ctx: &mut Ctx, kennung: &str, tag: NaiveDate) -> Result<Werte, Error> {
    let v = decuma_regelwerk::gueltig(ctx.db(), "verwaltung", kennung, tag).await?;
    v.map(|v| Werte::aus(&v.inhalt)).ok_or_else(|| {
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

pub(crate) async fn angabe_schreiben(ctx: &mut Ctx, schluessel: &str, wert: Option<Value>) -> Result<(), Error> {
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

/// The answer holding the start of the first Geschäftsjahr.
pub(crate) const BEGINN: &str = "first_fiscal_year_start";

/// The start of the first Geschäftsjahr: as stated, else the earliest recorded day of the Gründung
/// (the earliest day lists the most duties; kb fristen/jahreskalender.md leaves open which day of a
/// GmbH it is).
pub async fn beginn_erstes_geschaeftsjahr(ctx: &mut Ctx) -> Result<Option<NaiveDate>, Error> {
    Ok(beginn_und_frage(ctx).await?.0)
}

/// That start and whether it is asked (`pflichten::beginn_erstes_geschaeftsjahr`: a day taken from
/// the Gründung is a proposal, asked until stated).
pub async fn beginn_und_frage(ctx: &mut Ctx) -> Result<(Option<NaiveDate>, bool), Error> {
    let a = angaben(ctx).await?;
    let angegeben = a.get(BEGINN).and_then(|v| serde_json::from_value(v.clone()).ok());
    let gruendung = if angegeben.is_none() {
        crate::gruendung::erster_tag(ctx).await?
    } else {
        None
    };
    Ok(p::beginn_erstes_geschaeftsjahr(angegeben, &[gruendung]))
}

/// Whether the duties of the Geschäftsjahr ending on `stichtag` exist for this Mandant
/// (`pflichten::jahrespflichten`); those of a natürliche Person are not tied to a first Geschäftsjahr.
pub async fn jahrespflichten(ctx: &mut Ctx, stichtag: NaiveDate) -> Result<bool, Error> {
    if !kapitalgesellschaft(ctx).await? {
        return Ok(true);
    }
    Ok(p::jahrespflichten(beginn_erstes_geschaeftsjahr(ctx).await?, stichtag))
}

/// The key a duty is set aside under: Feststellung and Offenlegung per Geschäftsjahr (the year
/// before the calendar's), the others once.
fn zurueck_schluessel(pflicht: &str, jahr: i32) -> String {
    match pflicht {
        "feststellung" | "offenlegung" => format!("zurueckgelegt:{pflicht}:{}", jahr - 1),
        _ => format!("zurueckgelegt:{pflicht}"),
    }
}

async fn kapitalgesellschaft(ctx: &mut Ctx) -> Result<bool, Error> {
    let art: String = sqlx::query_scalar("select mandantenart from mandant")
        .fetch_one(ctx.db())
        .await?;
    Ok(art == "juristische_person")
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

// ---------- the calendar of further duties ----------

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct KalenderEintrag {
    pub id: String,
    pub pflicht: String,
    pub von: Option<NaiveDate>,
    #[serde(rename = "date")]
    pub datum: Option<NaiveDate>,
    #[serde(rename = "notice")]
    pub hinweis: Option<String>,
    /// The facts of the Mandant call for it.
    pub trifft_zu: bool,
    /// Set aside with this reason ("betrifft mich nicht"), or ruled out by the facts.
    pub zurueckgelegt: Option<String>,
    /// Where the duty lives when another page holds it (Feststellung, Offenlegung).
    pub verweis: Option<String>,
    /// What the books cannot tell: answer it with `obligation.set_inputs`.
    #[serde(rename = "question")]
    pub frage: Option<String>,
    pub norm: String,
    /// A voluntary application, not a duty: missing its day costs only an effect, said in `notice`
    /// once the day has passed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub voluntary: bool,
    /// What missing the day of a voluntary application costs (its Frist's `folge`).
    #[serde(skip)]
    #[schemars(skip)]
    pub folge: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Kalender {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "entries", alias = "eintraege")]
    pub eintraege: Vec<KalenderEintrag>,
    /// The answers the calendar reads, the amounts those of `jahr`.
    pub angaben: AngabenPayload,
    /// The amounts answered for the year before.
    pub angaben_vorjahr: AngabenPayload,
    /// The start of the first Geschäftsjahr of a Kapitalgesellschaft: as stated with
    /// `obligation.set_inputs`, else the earliest day of the Gründung. Duties of a Geschäftsjahr ending
    /// before it are not listed.
    pub first_fiscal_year_start: Option<NaiveDate>,
    /// Asked while that start is not known; until it is answered every year's duties are listed.
    pub first_fiscal_year_start_question: Option<String>,
}

/// The answers kept per calendar year.
const JAEHRLICH: [&str; 4] = [
    "erloese_nichtunternehmer_eu",
    "versendungen_eu",
    "eingaenge_eu",
    "expected_artistic_income",
];

/// The answers of `AngabenPayload`; the table also holds other keys (zurueckgelegt:*, gruendung).
const ANGABEN: [&str; 14] = [
    "pension_groups",
    "insured_through_ksk",
    "asks_about_employment_status",
    "employs_insured_staff",
    "self_employed_since",
    "artistic_activity_since",
    "expected_artistic_income",
    "kuenstlersozialabgabe_grundlage",
    "betriebsstaette",
    "versicherte_beschaeftigte_vorjahr",
    "kuenstler_entgelte_vorjahr",
    "erloese_nichtunternehmer_eu",
    "versendungen_eu",
    "eingaenge_eu",
];

const NORM: [(&str, &str); 11] = [
    ("rentenversicherung", "rv_meldung_monate"),
    ("rentenversicherung_befreiung", "rv_befreiung_jahre"),
    ("statusfeststellung", "statusfeststellung_monate"),
    ("kuenstlersozialkasse", "ksk_grenze"),
    ("rundfunkbeitrag", "rundfunkbeitrag_meldefenster"),
    ("lohnnachweis", "lohnnachweis"),
    ("kuenstlersozialabgabe", "kuenstlersozialabgabe_meldung"),
    ("oss", "oss_termine"),
    ("intrastat", "intrastat_versendung"),
    ("offenlegung", "offenlegung_monate"),
    ("transparenzregister", "transparenzregister_gebuehr"),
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
        "transparenzregister" => sp.pick(
            "No Geschäftsjahr closed yet; the notice after the founding is a step of the Gründung.",
            "Noch kein Geschäftsjahr abgeschlossen; die Mitteilung nach der Gründung ist ein Schritt der Gründung.",
        ),
        _ => sp.pick("Does not apply to this Mandant.", "Trifft hier nicht zu."),
    }
}

pub async fn kalender(ctx: &mut Ctx, jahr: i32) -> Result<Kalender, Error> {
    let jan =
        NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?;
    let w = werte(ctx, "pflichten", jan)
        .await?
        .mit(werte(ctx, "transparenzregister", jan).await?);
    let a = angaben(ctx).await?;
    let ja = |k: &str| a.get(k).and_then(Value::as_bool).unwrap_or(false);
    let betrag = |k: &str| {
        a.get(k)
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Betrag>().ok())
            .unwrap_or_default()
    };
    let kg = kapitalgesellschaft(ctx).await?;
    let sp = ctx.sprache;
    let (beginn, gefragt) = if kg {
        beginn_und_frage(ctx).await?
    } else {
        (None, false)
    };
    // Not stated: asked; a day of the Gründung is the proposal, without one every year's duties
    // stay listed (never hidden silently; vw-kal-012).
    let frage_beginn = gefragt.then(|| {
        let (en, de) = match beginn {
            Some(b) => (
                format!("When did the first Geschäftsjahr of the company begin? Proposed: {} (the earliest day of the Gründung); the calendar uses it until you state the day with obligation.set_inputs (first_fiscal_year_start).", b.format("%Y-%m-%d")),
                format!("Wann begann das erste Geschäftsjahr der Gesellschaft? Vorschlag: {} (der früheste Tag der Gründung); bis du den Tag angibst, gilt er für den Kalender.", b.format("%d.%m.%Y")),
            ),
            None => (
                "When did the first Geschäftsjahr of the company begin? Duties of Geschäftsjahre ending before it do not apply; until it is stated, every year's duties are listed. State first_fiscal_year_start with obligation.set_inputs.".to_string(),
                "Wann begann das erste Geschäftsjahr der Gesellschaft? Pflichten für Geschäftsjahre, die davor endeten, entfallen; bis du den Tag angibst, stehen die Pflichten jedes Jahres im Kalender.".to_string(),
            ),
        };
        ctx.warn("first_fiscal_year_start_question", &en, &de);
        match beginn {
            Some(b) => sp.pick(
                &format!("When did the first Geschäftsjahr of the company begin? (Proposed: {})", b.format("%Y-%m-%d")),
                &format!("Wann begann das erste Geschäftsjahr der Gesellschaft? (Vorschlag {})", b.format("%d.%m.%Y")),
            )
            .to_string(),
            None => sp
                .pick(
                    "When did the first Geschäftsjahr of the company begin?",
                    "Wann begann das erste Geschäftsjahr der Gesellschaft?",
                )
                .to_string(),
        }
    });
    // Triggers from the books beside the answers: the larger value counts, and the entry says what
    // the books show (kb verwaltung/weitere-pflichten-kalender.md, "Folgen für die Software").
    let b = aus_buechern(ctx, jahr).await?;
    let jahreswert = |k: &str, j: i32| {
        a.get(&format!("{k}:{j}"))
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Betrag>().ok())
    };
    let antwort = |v: Verlauf, k: &str| Verlauf {
        antwort_vorjahr: jahreswert(k, jahr - 1),
        antwort: jahreswert(k, jahr),
        ..v
    };
    let f = Fakten {
        versicherte_beschaeftigte_vorjahr: ja("versicherte_beschaeftigte_vorjahr"),
        kuenstler_entgelte_vorjahr: betrag("kuenstler_entgelte_vorjahr").max(b.kuenstler),
        ksa_grundlage: a
            .get("kuenstlersozialabgabe_grundlage")
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        oss: antwort(b.oss, "erloese_nichtunternehmer_eu"),
        versendung: antwort(b.versendung, "versendungen_eu"),
        eingang: antwort(b.eingang, "eingaenge_eu"),
        kapitalgesellschaft: kg,
        klein: false,
        betriebsstaette: ja("betriebsstaette"),
        beginn_erstes_geschaeftsjahr: beginn,
    };
    // The social insurance of a self-employed natürliche Person (#214): asked once she has a
    // Betrieb or answered.
    let datum = |k: &str| {
        a.get(k)
            .and_then(|v| serde_json::from_value::<NaiveDate>(v.clone()).ok())
    };
    let gruppen: Option<Vec<p::PensionGroup>> = a
        .get("pension_groups")
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let selbststaendig = !kg
        && (gruppen.is_some()
            || sqlx::query_scalar::<_, bool>("select exists(select 1 from betrieb)")
                .fetch_one(ctx.db())
                .await?);
    let sv_angaben = p::Selbststaendig {
        gruppen,
        versicherte_arbeitnehmer: ja("employs_insured_staff"),
        beginn: datum("self_employed_since"),
        kuenstlerisch_seit: datum("artistic_activity_since"),
        arbeitseinkommen: jahreswert("expected_artistic_income", jahr),
        ksk_versichert: a.get("insured_through_ksk").and_then(Value::as_bool),
        // Whole year: the artistic activity (else the self-employment) since 1 January at the latest;
        // an unknown start is not taken as one.
        ganzes_jahr: datum("artistic_activity_since")
            .or(datum("self_employed_since"))
            .is_some_and(|d| d <= jan),
        statusfrage: ja("asks_about_employment_status"),
    };
    let sv_eintraege = if selbststaendig {
        p::sozialversicherung(&w, jahr, &sv_angaben, sp)
    } else {
        vec![]
    };
    let heute = ctx.heute();
    let (sv, se) = p::intrastat_schwellen(&w);
    let mut eintraege: Vec<KalenderEintrag> = p::kalender(&w, jahr, &f, ctx.sprache)
        .into_iter()
        .chain(sv_eintraege)
        // Feststellung and Offenlegung live on their own page, with the Stichtag of the Mandant.
        .filter(|e| e.id != "feststellung" && e.id != "offenlegung")
        .map(|e| {
            let regel = NORM.iter().find(|(i, _)| *i == e.id).map(|x| x.1).unwrap_or("");
            let zurueck = a
                .get(&format!("zurueckgelegt:{}", e.id))
                .and_then(Value::as_str)
                .map(String::from);
            // What the books show, and what follows from it: a Hinweis with a Rückfrage, never the duty
            // itself (kb verwaltung/weitere-pflichten-kalender.md, "Folgen für die Software").
            let gefunden = match e.id.as_str() {
                "kuenstlersozialabgabe" if b.kuenstler > Betrag::ZERO => Some(format!(
                    "In den Büchern: Zahlungen {} an als Künstler oder Publizist markierte Geschäftspartner {}, ohne Umsatzsteuer.",
                    jahr - 1,
                    Sprache::De.eur(b.kuenstler)
                )),
                "oss"
                    if f.oss.vorjahr.max(f.oss.laufend()) > Betrag::ZERO
                        || f.oss.antwort.or(f.oss.antwort_vorjahr).is_some() =>
                {
                    Some(format!(
                    "In den Büchern: Erlöse an Verbraucher in anderen EU-Staaten {} {}, {} bisher {}. Es zählen nur Fernverkäufe und Leistungen nach § 3a Abs. 5 Satz 2 UStG: Für ein Jahr mit deiner Angabe gilt sie statt des Werts aus den Büchern.{}{}",
                    jahr - 1,
                    Sprache::De.eur(f.oss.vorjahr),
                    jahr,
                    Sprache::De.eur(f.oss.laufend()),
                    [(jahr - 1, f.oss.antwort_vorjahr), (jahr, f.oss.antwort)]
                        .iter()
                        .filter_map(|(j, x)| x.map(|x| format!(" Deine Angabe {j}: {}.", Sprache::De.eur(x))))
                        .collect::<String>(),
                    if p::oss_schwelle_gilt(&w, f.oss.oss_jahre().0) {
                        ""
                    } else {
                        " Im Vorjahr über der Schwelle: Sie gilt im ganzen Jahr nicht."
                    }
                    ))
                }
                "intrastat" if f.versendung.massgeblich().max(f.eingang.massgeblich()) > Betrag::ZERO => {
                    let richtung = |name: &str, v: &Verlauf, schwelle: Betrag| {
                        let ab = match p::intrastat_ab(schwelle, v) {
                            Some(Some(m)) => format!("Pflicht ab {}", MONATE[m as usize - 1]),
                            Some(None) => "über der Schwelle".into(),
                            None => "unter der Schwelle".into(),
                        };
                        let angabe = |x: Option<Betrag>, buecher: Betrag| {
                            x.filter(|a| *a > buecher)
                                .map(|a| format!(", nach deiner Angabe {}", Sprache::De.eur(a)))
                                .unwrap_or_default()
                        };
                        format!(
                            "{name} {} {}{}, {jahr} bisher {}{} ({ab})",
                            jahr - 1,
                            Sprache::De.eur(v.vorjahr),
                            angabe(v.antwort_vorjahr, v.vorjahr),
                            Sprache::De.eur(v.laufend()),
                            angabe(v.antwort, v.laufend())
                        )
                    };
                    Some(format!(
                        "In den Büchern: {}; {}. Der Statistische Wert schließt Beförderungskosten bis zur Grenze ein.",
                        richtung("Versendung", &f.versendung, sv),
                        richtung("Eingang", &f.eingang, se)
                    ))
                }
                _ => None,
            }
            .filter(|_| e.eintrag);
            KalenderEintrag {
                frage: e
                    .frage
                    .or_else(|| p::frage(sp, &e.id).filter(|_| e.eintrag).map(String::from))
                    .filter(|_| zurueck.is_none()),
                // A voluntary application after its day: the consequence, never "missed".
                hinweis: match (gefunden.or(e.hinweis), e.folge.clone().filter(|_| e.datum.is_some_and(|d| d < heute))) {
                    (Some(h), Some(f)) => Some(format!("{h} {f}")),
                    (h, f) => h.or(f),
                },
                voluntary: e.freiwillig,
                folge: e.folge,
                zurueckgelegt: zurueck.or_else(|| {
                    (!e.eintrag).then(|| e.grund.unwrap_or_else(|| nicht_grund(sp, &e.id).to_string()))
                }),
                trifft_zu: e.eintrag,
                norm: w.norm(regel).0,
                id: e.id,
                pflicht: e.pflicht,
                von: e.von,
                datum: e.datum,
                verweis: None,
            }
        })
        .collect();
    // Feststellung and Offenlegung of the year before: dates and records of the year-end.
    if let (true, Some(st)) = (kg, decuma_abschluss::befehle::stand(ctx, jahr - 1).await?)
        && p::jahrespflichten(beginn, st.stichtag)
    {
        // Books in Decuma from a later day (a company taken over): the duties stay with their Frist,
        // to be met outside Decuma, and are asked about once (kb fristen/jahreskalender.md).
        let buecher_ab: Option<NaiveDate> = sqlx::query_scalar("select min(datum) from buchung")
            .fetch_one(ctx.db())
            .await?;
        let aussen = p::ausserhalb(buecher_ab, st.stichtag);
        if let Some(t) = eintraege.iter_mut().find(|e| e.id == "transparenzregister") {
            t.datum = Some(st.termine.feststellung);
        }
        for (id, pflicht, datum, am) in [
            (
                "feststellung",
                format!("Feststellung Jahresabschluss {}", jahr - 1),
                st.termine.feststellung,
                st.festgestellt_am,
            ),
            (
                "offenlegung",
                format!("Hinterlegung oder Offenlegung {}", jahr - 1),
                st.termine.offenlegung,
                st.offengelegt_am,
            ),
        ] {
            let zurueck = a
                .get(&zurueck_schluessel(id, jahr))
                .and_then(Value::as_str)
                .map(String::from);
            let vor = jahr - 1;
            let frage = (aussen && id == "feststellung" && zurueck.is_none()).then(|| match sp {
                Sprache::De => format!(
                    "Die Bücher {vor} liegen nicht in Decuma. Sind der Jahresabschluss {vor} festgestellt und offengelegt und die Erklärungen {vor} abgegeben? Was erledigt ist, legst du mit „Betrifft mich nicht“ und dem Tag als Grund zurück."
                ),
                Sprache::En => format!(
                    "The books of {vor} are not in Decuma. Are the Jahresabschluss {vor} festgestellt and disclosed and the returns of {vor} filed? Set aside what is done with obligation.set_aside, the day as reason."
                ),
            });
            eintraege.push(KalenderEintrag {
                id: id.into(),
                pflicht,
                von: None,
                datum: Some(datum),
                hinweis: am
                    .map(|d| format!("{} {}", sp.pick("recorded on", "festgehalten am"), sp.tag(d)))
                    .or_else(|| {
                        aussen.then(|| {
                            sp.pick("to be met outside Decuma", "außerhalb von Decuma zu erfüllen")
                                .into()
                        })
                    }),
                trifft_zu: true,
                zurueckgelegt: zurueck,
                frage,
                verweis: (!aussen).then(|| format!("#/steuern/jahresabschluss/{}", jahr - 1)),
                voluntary: false,
                folge: None,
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
        angaben: angaben_des_jahres(&a, jahr)?,
        angaben_vorjahr: angaben_des_jahres(&a, jahr - 1)?,
        first_fiscal_year_start: beginn,
        first_fiscal_year_start_question: frage_beginn,
    })
}

/// The answers as given for `jahr`: the amounts of One-Stop-Shop and Intrastat are kept per year.
fn angaben_des_jahres(a: &std::collections::HashMap<String, Value>, jahr: i32) -> Result<AngabenPayload, Error> {
    let mut m: serde_json::Map<String, Value> = a
        .iter()
        .filter(|(k, _)| ANGABEN.contains(&k.as_str()) && !JAEHRLICH.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for k in JAEHRLICH {
        if let Some(v) = a.get(&format!("{k}:{jahr}")) {
            m.insert(k.into(), v.clone());
        }
    }
    m.insert("year".into(), jahr.into());
    serde_json::from_value(Value::Object(m)).map_err(internal)
}

/// What the books show for the triggers of `jahr`: the year before and the running year by month,
/// summed over the Betriebe (the thresholds are the Unternehmer's).
#[derive(Default)]
struct Buecher {
    /// Künstlersozialabgabe: the Entgelte of the year before by the day of payment.
    kuenstler: Betrag,
    oss: Verlauf,
    versendung: Verlauf,
    eingang: Verlauf,
}

fn monat_dazu(v: &mut Verlauf, vorjahr: bool, monat: u32, x: Betrag) {
    if vorjahr {
        v.vorjahr += x;
    } else {
        match v.monate.iter_mut().find(|m| m.0 == monat) {
            Some(m) => m.1 += x,
            None => v.monate.push((monat, x)),
        }
    }
}

async fn aus_buechern(ctx: &mut Ctx, jahr: i32) -> Result<Buecher, Error> {
    let mut out = Buecher::default();
    let betriebe: Vec<Uuid> = sqlx::query_scalar("select id from betrieb").fetch_all(ctx.db()).await?;
    // Partners marked as Künstler or Publizist whose payments count (not a juristische Person, OHG,
    // KG or Verwertungsgesellschaft).
    let marken = angaben(ctx).await?;
    let kuenstler: Vec<Uuid> = marken
        .iter()
        .filter(|(k, v)| k.starts_with("kuenstler:") && **v == Value::Bool(true))
        .filter_map(|(k, _)| k[10..].parse::<Uuid>().ok())
        .filter(|id| {
            marken
                .get(&format!("kuenstler_art:{id}"))
                .and_then(|a| serde_json::from_value::<p::KuenstlerArt>(a.clone()).ok())
                .is_none_or(p::KuenstlerArt::zaehlt)
        })
        .collect();
    for b in betriebe {
        // The Kontenplan of the running year (a year before its rule data has no books to read).
        let (Some(von), Some(bis)) = (
            NaiveDate::from_ymd_opt(jahr - 1, 1, 1),
            NaiveDate::from_ymd_opt(jahr, 12, 31),
        ) else {
            continue;
        };
        let Ok(plan) = decuma_buchhaltung::journal::plan(ctx, b, bis, true).await else {
            continue;
        };
        let konten = |f: &dyn Fn(&decuma_buchhaltung::journal::Konto) -> bool| -> Vec<String> {
            plan.konten
                .values()
                .filter(|k| f(k))
                .map(|k| k.nummer.clone())
                .collect()
        };
        let ertrag = konten(&|k| k.art == "ertrag");
        // Revenue to consumers in other member states, net (Soll minus Haben of the revenue lines).
        let v: Vec<(i32, i32, Betrag)> = sqlx::query_as(
            "select extract(year from b.datum)::int, extract(month from b.datum)::int,
                    coalesce(sum(case when l.seite = 'haben' then l.betrag else -l.betrag end), 0)
               from buchungszeile l join buchung b on b.id = l.buchung_id
              where b.betrieb_id = $1 and b.datum between $2 and $3 and l.konto = any($4)
                and exists (select 1 from buchung_partner p join geschaeftspartner g on g.id = p.geschaeftspartner_id
                             where p.buchung_id = b.id and g.sitz = 'eu' and g.kundenart = 'verbraucher')
              group by 1, 2",
        )
        .bind(b)
        .bind(von)
        .bind(bis)
        .bind(&ertrag)
        .fetch_all(ctx.db())
        .await?;
        for (j, m, x) in v {
            monat_dazu(&mut out.oss, j < jahr, m as u32, x);
        }
        // The bases of intra-Community deliveries (Versendung) and acquisitions (Eingang) by month.
        let basis: Vec<(i32, i32, bool, Betrag)> = sqlx::query_as(
            "select extract(year from b.datum)::int, extract(month from b.datum)::int, l.steuerschluessel = 'FREI_IGL',
                    coalesce(sum(case when l.seite = 'soll' then l.betrag else -l.betrag end), 0)
               from buchungszeile l join buchung b on b.id = l.buchung_id
              where b.betrieb_id = $1 and b.datum between $2 and $3 and l.rolle = 'basis'
                and l.steuerschluessel = any(array['FREI_IGL', 'IGE_19', 'IGE_7', 'IGE_FREI'])
              group by 1, 2, 3",
        )
        .bind(b)
        .bind(von)
        .bind(bis)
        .fetch_all(ctx.db())
        .await?;
        for (j, m, versendung, x) in basis {
            if versendung {
                monat_dazu(&mut out.versendung, j < jahr, m as u32, -x);
            } else {
                monat_dazu(&mut out.eingang, j < jahr, m as u32, x);
            }
        }
        // Künstlersozialabgabe (§ 25 KSVG): the net expense of each Buchung with a counted partner, by
        // its share paid in the year before (as the EÜR reads payments: the parts of `zahlung` over the
        // open item, or the day of a Buchung that moves money itself).
        let aufwand = konten(&|k| k.art == "aufwand");
        let rolle = |k: &str| plan.konten.get(k).and_then(|x| x.rolle.clone());
        let zeilen: Vec<(Uuid, NaiveDate, String, String, Betrag)> = sqlx::query_as(
            "select b.id, b.datum, l.konto, l.seite, l.betrag from buchungszeile l join buchung b on b.id = l.buchung_id
               join buchung_partner p on p.buchung_id = b.id where b.betrieb_id = $1 and p.geschaeftspartner_id = any($2)",
        )
        .bind(b)
        .bind(&kuenstler)
        .fetch_all(ctx.db())
        .await?;
        let ids: Vec<Uuid> = zeilen.iter().map(|z| z.0).collect();
        let zahlungen: Vec<(Uuid, Betrag, NaiveDate)> =
            sqlx::query_as("select posten_id, betrag, datum from zahlung where posten_id = any($1)")
                .bind(&ids)
                .fetch_all(ctx.db())
                .await?;
        // Per Buchung: day, net expense, the open item (or else the gross, Soll), money moved itself.
        let mut je: std::collections::BTreeMap<Uuid, (NaiveDate, Betrag, Betrag, Betrag, bool)> = Default::default();
        for (id, datum, konto, seite, betrag) in zeilen {
            let e = je
                .entry(id)
                .or_insert((datum, Betrag::ZERO, Betrag::ZERO, Betrag::ZERO, false));
            let vz = if seite == "soll" { betrag } else { -betrag };
            if aufwand.contains(&konto) {
                e.1 += vz;
            }
            if seite == "soll" {
                e.3 += betrag;
            }
            match rolle(&konto).as_deref() {
                Some("verbindlichkeiten") => e.2 -= vz,
                Some("bank" | "kasse" | "privateinlage") => e.4 = true,
                _ => {}
            }
        }
        for (id, (datum, netto, posten, soll, geld)) in je {
            // A capture paid at once is its own payment (its gross in `zahlung`).
            let basis = if posten.is_zero() { soll } else { posten };
            let teile: Vec<(NaiveDate, Betrag)> = zahlungen
                .iter()
                .filter(|z| z.0 == id && !basis.is_zero())
                .map(|z| (z.2, z.1 / basis))
                .collect();
            let anteile = if teile.is_empty() && geld {
                vec![(datum, Betrag::ONE)]
            } else {
                teile
            };
            for (tag, anteil) in anteile {
                if tag.year() == jahr - 1 {
                    out.kuenstler += (netto * anteil).round_dp(2);
                }
            }
        }
    }
    Ok(out)
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KuenstlerPayload {
    #[serde(rename = "business_partner_id")]
    pub geschaeftspartner_id: Uuid,
    /// Marked as Künstler or Publizist: its fees count for the Künstlersozialabgabe. Whether a
    /// service is artistic depends on your case.
    pub kuenstler: bool,
    /// The legal form of the partner: payments to a juristische Person, OHG, KG or
    /// Verwertungsgesellschaft do not count (§ 25 Abs. 2 KSVG). Left out: counted.
    #[serde(default)]
    #[serde(rename = "kind")]
    pub art: Option<p::KuenstlerArt>,
}

pub struct KuenstlerMarkieren;

impl Command for KuenstlerMarkieren {
    const NAME: &'static str = "business_partner.mark_as_kuenstler";
    const DESCRIPTION: &'static str = "Marks a Geschäftspartner as Künstler or Publizist (or removes the mark): the fees booked to it count for the Künstlersozialabgabe in the calendar of duties.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = KuenstlerPayload;
    type Output = KuenstlerPayload;
    async fn handle(p: KuenstlerPayload, ctx: &mut Ctx) -> Result<KuenstlerPayload, Error> {
        let da: bool = sqlx::query_scalar("select exists(select 1 from geschaeftspartner where id = $1)")
            .bind(p.geschaeftspartner_id)
            .fetch_one(ctx.db())
            .await?;
        if !da {
            return Err(Error::new(decuma_commands::Code::NotFound, "no such Geschäftspartner")
                .de("Diesen Geschäftspartner gibt es nicht."));
        }
        angabe_schreiben(
            ctx,
            &format!("kuenstler:{}", p.geschaeftspartner_id),
            Some(Value::Bool(p.kuenstler)),
        )
        .await?;
        if let Some(art) = p.art {
            angabe_schreiben(
                ctx,
                &format!("kuenstler_art:{}", p.geschaeftspartner_id),
                Some(json!(art)),
            )
            .await?;
        }
        Ok(p)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "KuenstlerLesenPayload")]
pub struct PartnerPayload {
    #[serde(rename = "business_partner_id")]
    pub geschaeftspartner_id: Uuid,
}

pub struct KuenstlerLesen;

impl Command for KuenstlerLesen {
    const NAME: &'static str = "business_partner.get_kuenstler";
    const DESCRIPTION: &'static str = "Whether a Geschäftspartner is marked as Künstler or Publizist for the Künstlersozialabgabe, and its legal form when given.";
    const KIND: Kind = Kind::Query;
    type Payload = PartnerPayload;
    type Output = KuenstlerPayload;
    async fn handle(p: PartnerPayload, ctx: &mut Ctx) -> Result<KuenstlerPayload, Error> {
        let a = angaben(ctx).await?;
        Ok(KuenstlerPayload {
            kuenstler: a.get(&format!("kuenstler:{}", p.geschaeftspartner_id)) == Some(&Value::Bool(true)),
            art: a
                .get(&format!("kuenstler_art:{}", p.geschaeftspartner_id))
                .and_then(|v| serde_json::from_value(v.clone()).ok()),
            geschaeftspartner_id: p.geschaeftspartner_id,
        })
    }
}

pub struct KalenderLesen;

impl Command for KalenderLesen {
    const NAME: &'static str = "obligation.calendar";
    const DESCRIPTION: &'static str = "The further duties of a year (Rundfunkbeitrag, Lohnnachweis, Künstlersozialabgabe, One-Stop-Shop, Intrastat, IHK-Beitrag; Feststellung and Offenlegung linked to their page; for a self-employed person the Hinweise on Rentenversicherung, Künstlersozialkasse and Statusfeststellung) with their days, whether the answers of the Mandant call for each, and what is set aside with its reason.";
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
    #[serde(rename = "year")]
    pub jahr: i32,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AngabenPayload {
    #[serde(default)]
    pub betriebsstaette: Option<bool>,
    /// Which rule of § 24 KSVG applies: abs1 (publisher, agency, advertising for others; no limit) or
    /// abs2 (own advertising or use; only above the limit).
    #[serde(default)]
    pub kuenstlersozialabgabe_grundlage: Option<p::KsaGrundlage>,
    #[serde(default)]
    pub versicherte_beschaeftigte_vorjahr: Option<bool>,
    #[serde(default)]
    pub kuenstler_entgelte_vorjahr: Option<Betrag>,
    /// The calendar year the three amounts below concern; default the current year.
    #[serde(default)]
    #[serde(rename = "year")]
    pub jahr: Option<i32>,
    /// Distance sales and services under § 3a Abs. 5 Satz 2 UStG to non-business customers in other
    /// member states, net, in `jahr`. Given, it replaces the value from the books for that year.
    #[serde(default)]
    pub erloese_nichtunternehmer_eu: Option<Betrag>,
    /// The statistical value of goods sent to other member states in `jahr`, sales or not; the
    /// larger of it and the books counts.
    #[serde(default)]
    pub versendungen_eu: Option<Betrag>,
    /// The statistical value of goods received from other member states in `jahr`, as above.
    #[serde(default)]
    pub eingaenge_eu: Option<Betrag>,
    /// The day the first Geschäftsjahr of the company began: duties of Geschäftsjahre ending before
    /// it are not listed.
    #[serde(default)]
    pub first_fiscal_year_start: Option<NaiveDate>,
    /// A self-employed natürliche Person: the groups of § 2 Satz 1 SGB VI that describe her
    /// activity as she sees it; empty: none of them. Decuma never decides the group.
    #[serde(default)]
    pub pension_groups: Option<Vec<p::PensionGroup>>,
    /// Regularly employs an insured employee in connection with the activity (trainees count,
    /// geringfügig Beschäftigte do not; § 2 Satz 2 SGB VI).
    #[serde(default)]
    pub employs_insured_staff: Option<bool>,
    /// The day the self-employed activity was taken up.
    #[serde(default)]
    pub self_employed_since: Option<NaiveDate>,
    /// The day the artistic or publicist activity was first taken up.
    #[serde(default)]
    pub artistic_activity_since: Option<NaiveDate>,
    /// The expected Arbeitseinkommen in `year` from the artistic or publicist activity.
    #[serde(default)]
    pub expected_artistic_income: Option<Betrag>,
    /// Currently insured through the Künstlersozialkasse (§ 3 Abs. 3 KSVG).
    #[serde(default)]
    pub insured_through_ksk: Option<bool>,
    /// The person asks whether she is self-employed or employed (Scheinselbständigkeit): the
    /// Statusfeststellung is listed also without Nr. 9.
    #[serde(default)]
    pub asks_about_employment_status: Option<bool>,
}

pub struct AngabenSetzen;

impl Command for AngabenSetzen {
    const NAME: &'static str = "obligation.set_inputs";
    const DESCRIPTION: &'static str = "Answers the questions behind the calendar of further duties (Betriebsstätte, insured employees, fees to artists, sales and trade in goods with other member states; for a self-employed person the groups of § 2 SGB VI, the start, the artistic activity); each answer can be changed.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AngabenPayload;
    type Output = Kalender;
    async fn handle(p: AngabenPayload, ctx: &mut Ctx) -> Result<Kalender, Error> {
        let b = |x: Option<Betrag>| x.map(|b| json!(b.to_string()));
        for (k, v) in [
            ("betriebsstaette", p.betriebsstaette.map(Value::from)),
            (
                "kuenstlersozialabgabe_grundlage",
                p.kuenstlersozialabgabe_grundlage.map(|g| json!(g)),
            ),
            (
                "versicherte_beschaeftigte_vorjahr",
                p.versicherte_beschaeftigte_vorjahr.map(Value::from),
            ),
            ("kuenstler_entgelte_vorjahr", b(p.kuenstler_entgelte_vorjahr)),
            (BEGINN, p.first_fiscal_year_start.map(|d| json!(d))),
            ("pension_groups", p.pension_groups.map(|g| json!(g))),
            ("employs_insured_staff", p.employs_insured_staff.map(Value::from)),
            ("self_employed_since", p.self_employed_since.map(|d| json!(d))),
            ("artistic_activity_since", p.artistic_activity_since.map(|d| json!(d))),
            ("insured_through_ksk", p.insured_through_ksk.map(Value::from)),
            (
                "asks_about_employment_status",
                p.asks_about_employment_status.map(Value::from),
            ),
        ] {
            if let Some(v) = v {
                angabe_schreiben(ctx, k, Some(v)).await?;
            }
        }
        let j = p.jahr.unwrap_or(ctx.heute().year());
        for (k, v) in [
            ("erloese_nichtunternehmer_eu", b(p.erloese_nichtunternehmer_eu)),
            ("versendungen_eu", b(p.versendungen_eu)),
            ("eingaenge_eu", b(p.eingaenge_eu)),
            ("expected_artistic_income", b(p.expected_artistic_income)),
        ] {
            if let Some(v) = v {
                angabe_schreiben(ctx, &format!("{k}:{j}"), Some(v)).await?;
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
    /// The year of the calendar; Feststellung and Offenlegung are set aside for its year before
    /// only. Default the current year.
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(rename = "reason")]
    pub grund: String,
}

pub struct Zuruecklegen;

impl Command for Zuruecklegen {
    const NAME: &'static str = "obligation.set_aside";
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
        let jahr = p.year.unwrap_or(ctx.heute().year());
        angabe_schreiben(ctx, &zurueck_schluessel(&p.pflicht, jahr), Some(json!(p.grund.trim()))).await?;
        kalender(ctx, jahr).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AufnehmenPayload {
    pub pflicht: String,
    /// The year of the calendar, as for `obligation.set_aside`.
    #[serde(default)]
    pub year: Option<i32>,
}

pub struct Aufnehmen;

impl Command for Aufnehmen {
    const NAME: &'static str = "obligation.restore";
    const DESCRIPTION: &'static str = "Takes a duty set aside up again.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AufnehmenPayload;
    type Output = Kalender;
    async fn handle(p: AufnehmenPayload, ctx: &mut Ctx) -> Result<Kalender, Error> {
        let jahr = p.year.unwrap_or(ctx.heute().year());
        angabe_schreiben(ctx, &zurueck_schluessel(&p.pflicht, jahr), None).await?;
        kalender(ctx, jahr).await
    }
}

// ---------- into frist.list ----------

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
        schonfrist_bis: None,
        verschoben: vec![],
        feiertagspruefung: fristen::Feiertagspruefung::VerschiebungNichtAngewandt,
        hinweis: String::new(),
        lage,
        tage: (bis - heute).num_days(),
        folge: (lage != fristen::Lage::Offen).then_some(folge).flatten(),
        folge_ohne_zahllast: None,
        norm: norm.0,
        quelle_url: norm.1,
        antrag_id: None,
        bescheid_id: None,
        anlagen: vec![],
        conditional: false,
        amount: None,
        voluntary: false,
        remind_on: None,
    }
}

/// The Fristen of this block in `frist.list`: Feststellung and Offenlegung until recorded (a
/// Kapitalgesellschaft), and every duty of the calendar that applies and is not set aside.
pub async fn fristen(ctx: &mut Ctx, jahr: i32) -> Result<Vec<fristen::Frist>, Error> {
    let jan = NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| internal("year"))?;
    // A year before the rule data has no such Fristen.
    let (Ok(w), Ok(t)) = (
        werte(ctx, "pflichten", jan).await,
        werte(ctx, "transparenzregister", jan).await,
    ) else {
        return Ok(vec![]);
    };
    let w = w.mit(t);
    let k = kalender(ctx, jahr).await?;
    let mut out = vec![];
    for e in &k.eintraege {
        let Some(bis) = e.datum.filter(|d| d.year() == jahr) else {
            continue;
        };
        if !e.trifft_zu || e.zurueckgelegt.is_some() {
            continue;
        }
        // Recorded in the year-end: no Frist any more.
        if e.verweis.is_some() && e.hinweis.is_some() {
            continue;
        }
        let regel = NORM
            .iter()
            .find(|(i, _)| *i == e.id)
            .map(|x| x.1)
            .unwrap_or("feststellung_monate_klein");
        let folge = if e.id == "offenlegung" {
            Some(ordnungsgeld_text(ctx.sprache, &werte(ctx, "offenlegung", jan).await?))
        } else {
            e.folge.clone()
        };
        out.push(fristen::Frist {
            voluntary: e.voluntary,
            remind_on: None,
            ..frist(
                ctx,
                &e.id,
                e.pflicht.clone(),
                e.von.unwrap_or(bis),
                bis,
                w.norm(regel),
                folge,
            )
        });
    }
    Ok(out)
}

const MONATE: [&str; 12] = [
    "Januar",
    "Februar",
    "März",
    "April",
    "Mai",
    "Juni",
    "Juli",
    "August",
    "September",
    "Oktober",
    "November",
    "Dezember",
];
