//! The running tax estimate of a natürliche Person in `tax_payment.outlook` (#207; kb
//! einkommensteuer/steuerschaetzung-und-ruecklage.md) and the statements it reads besides the books
//! (`tax_payment.set_estimate_input`): stored per Person, year and kind, so every read, by a human,
//! the screen or an agent, rests on the same facts. The rules live in decuma_einkommensteuer::estimate.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_einkommensteuer::estimate as es;
use decuma_einkommensteuer::veranlagung::{Betrieb, Einkunftsart};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{internal, validation};

/// The kinds of statement (one current value per Person, year, kind and Betrieb).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    /// The person's own forecast of the profit of a Betrieb for the year: `{ "profit": "..." }`.
    Forecast,
    /// The profit estimate of the Fragebogen zur steuerlichen Erfassung (year of the start).
    Questionnaire,
    /// Facts of a Gewerbebetrieb: `financing_costs` (interest, rents, leases, licences of the year),
    /// `holdings`, `real_estate`.
    Business,
    /// Wages beside the Betriebe: income after Werbungskosten, Lohnsteuer, Solidaritätszuschlag and
    /// Kirchensteuer withheld, the pension contributions, `pension_cap_reduced`.
    Wages,
    /// Rent, pensions and other income taxed by the tariff: `{ "amount": "..." }`.
    OtherIncome,
    /// Kapitalerträge that bore Kapitalertragsteuer: stored and never counted (§ 43 Abs. 5 EStG).
    CapitalIncome,
    /// Contributions of the year (Altersvorsorge, Kranken- and Pflegeversicherung, others).
    Vorsorge,
    /// Church membership, Land of residence, and in Baden-Württemberg denomination and postcode.
    Church,
    /// The spouse under Zusammenveranlagung: income outside these books, contributions, church
    /// membership, whether both belong to the same church, and the Kirchensteuer of the last
    /// Bescheid when no Kirchensteuer is estimated (`income`, `vorsorge`, `church_member`,
    /// `same_church`, `church_tax_last_bescheid`). The Betriebe of the books count for the couple.
    Spouse,
    /// No Vorauszahlungsbescheid exists because none were fixed: `{ "fixed": false }`. Without it
    /// and without a Bescheid there is no monthly reserve ("already paid" would be a guess).
    Prepayments,
}

impl InputKind {
    fn name(self) -> &'static str {
        match self {
            Self::Forecast => "forecast",
            Self::Questionnaire => "questionnaire",
            Self::Business => "business",
            Self::Wages => "wages",
            Self::OtherIncome => "other_income",
            Self::CapitalIncome => "capital_income",
            Self::Vorsorge => "vorsorge",
            Self::Church => "church",
            Self::Prepayments => "prepayments",
            Self::Spouse => "spouse",
        }
    }
    fn per_betrieb(self) -> bool {
        matches!(self, Self::Forecast | Self::Questionnaire | Self::Business)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Profit {
    profit: Betrag,
}

#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct BusinessFacts {
    #[serde(default)]
    financing_costs: Option<Betrag>,
    #[serde(default)]
    holdings: bool,
    #[serde(default)]
    real_estate: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Amount {
    amount: Betrag,
    #[serde(default)]
    #[allow(dead_code)]
    description: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Fixed {
    fixed: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ChurchFacts {
    member: bool,
    /// Two letters of the Land of residence (BY, BW, NW, ...).
    #[serde(default)]
    land: Option<String>,
    #[serde(default)]
    roman_catholic: Option<bool>,
    #[serde(default)]
    postcode: Option<String>,
}

const LAENDER: [&str; 16] = [
    "BW", "BY", "BE", "BB", "HB", "HH", "HE", "MV", "NI", "NW", "RP", "SL", "SN", "ST", "SH", "TH",
];

/// Checks a value against its kind; the error names the field.
fn pruefen(kind: InputKind, v: &Value) -> Result<(), Error> {
    let falsch = |e: serde_json::Error| {
        validation(
            format!("value for {}: {e}", kind.name()),
            format!("Wert für {}: {e}", kind.name()),
        )
    };
    match kind {
        InputKind::Forecast | InputKind::Questionnaire => serde_json::from_value::<Profit>(v.clone()).map(drop),
        InputKind::Business => serde_json::from_value::<BusinessFacts>(v.clone()).map(drop),
        InputKind::Wages => serde_json::from_value::<es::Wages>(v.clone()).map(drop),
        InputKind::OtherIncome => serde_json::from_value::<Amount>(v.clone()).map(drop),
        InputKind::CapitalIncome => serde_json::from_value::<es::CapitalIncome>(v.clone()).map(drop),
        InputKind::Vorsorge => serde_json::from_value::<es::VorsorgeInput>(v.clone()).map(drop),
        InputKind::Prepayments => serde_json::from_value::<Fixed>(v.clone()).map(drop),
        InputKind::Spouse => serde_json::from_value::<es::Spouse>(v.clone()).map(drop),
        InputKind::Church => {
            let c = serde_json::from_value::<ChurchFacts>(v.clone()).map_err(falsch)?;
            if c.member && !c.land.as_deref().is_some_and(|l| LAENDER.contains(&l)) {
                return Err(validation(
                    "land: the two letters of the Land of residence (BY, BW, NW, ...)",
                    "land: die zwei Buchstaben des Landes, in dem du wohnst (BY, BW, NW, ...)",
                ));
            }
            Ok(())
        }
    }
    .map_err(falsch)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EstimateInputPayload {
    pub year: i32,
    pub kind: InputKind,
    /// The Betrieb of a forecast, questionnaire or business statement.
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// The Person; default the only one of the Mandant.
    #[serde(default)]
    pub person_id: Option<Uuid>,
    /// The statement, shaped by `kind`; null takes it back.
    #[serde(default)]
    pub value: Option<Value>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct StoredInput {
    pub kind: InputKind,
    pub betrieb_id: Option<Uuid>,
    pub value: Value,
    pub recorded_at: chrono::DateTime<chrono::Utc>,
}

async fn person(ctx: &mut Ctx, id: Option<Uuid>) -> Result<Uuid, Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar("select id from person order by angelegt_am, id")
        .fetch_all(ctx.db())
        .await?;
    match id {
        Some(i) if ids.contains(&i) => Ok(i),
        Some(_) => Err(validation(
            "person_id: no Person of this Mandant",
            "person_id: keine Person dieses Mandanten",
        )),
        None => ids
            .first()
            .copied()
            .ok_or_else(|| validation("the Mandant has no Person", "Der Mandant hat keine Person.")),
    }
}

pub struct EingabeSetzen;

impl Command for EingabeSetzen {
    const NAME: &'static str = "tax_payment.set_estimate_input";
    const DESCRIPTION: &'static str = "Stores a statement the tax estimate of a natürliche Person reads besides the books, for one year: the own forecast or the Fragebogen estimate of the profit of a Betrieb, facts of a Gewerbebetrieb (financing costs, holdings, real estate), wages with the tax withheld, other income in the tariff, capital income with Abgeltungsteuer (kept, never counted), Vorsorge contributions, church membership, the spouse under Zusammenveranlagung, that no Vorauszahlungen were fixed. The newest statement per kind holds; value null takes it back.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Administration);
    type Payload = EstimateInputPayload;
    type Output = Vec<StoredInput>;
    async fn handle(p: EstimateInputPayload, ctx: &mut Ctx) -> Result<Vec<StoredInput>, Error> {
        let art: String = sqlx::query_scalar("select mandantenart from mandant")
            .fetch_one(ctx.db())
            .await?;
        if art != "natuerliche_person" {
            return Err(Error::new(
                Code::NotAllowed,
                "the tax estimate with these statements is for a natürliche Person",
            )
            .de("Die Steuerschätzung mit diesen Angaben gibt es für eine natürliche Person."));
        }
        let pid = person(ctx, p.person_id).await?;
        match (p.kind.per_betrieb(), p.betrieb_id) {
            (true, Some(b)) => {
                let da: bool = sqlx::query_scalar("select exists(select 1 from betrieb where id = $1)")
                    .bind(b)
                    .fetch_one(ctx.db())
                    .await?;
                if !da {
                    return Err(validation(
                        "betrieb_id: no Betrieb of this Mandant",
                        "betrieb_id: kein Betrieb dieses Mandanten",
                    ));
                }
            }
            (true, None) => {
                return Err(validation(
                    "betrieb_id is required for this kind",
                    "betrieb_id fehlt für diese Angabe",
                ));
            }
            (false, Some(_)) => {
                return Err(validation(
                    "betrieb_id belongs to forecast, questionnaire or business only",
                    "betrieb_id gehört nur zu forecast, questionnaire oder business",
                ));
            }
            (false, None) => {}
        }
        if let Some(v) = &p.value {
            pruefen(p.kind, v)?;
        }
        sqlx::query(
            "insert into estimate_input (mandant_id, id, person_id, betrieb_id, jahr, art, wert, actor, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(pid)
        .bind(p.betrieb_id)
        .bind(p.year)
        .bind(p.kind.name())
        .bind(&p.value)
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        stored(ctx, pid, p.year).await
    }
}

/// The current statements of the only Person of the Mandant for a year; none without a Person.
pub async fn inputs(ctx: &mut Ctx, jahr: i32) -> Result<Vec<StoredInput>, Error> {
    match person(ctx, None).await {
        Ok(p) => stored(ctx, p, jahr).await,
        Err(_) => Ok(vec![]),
    }
}

/// The current statements of a Person for a year.
async fn stored(ctx: &mut Ctx, person: Uuid, jahr: i32) -> Result<Vec<StoredInput>, Error> {
    #[allow(clippy::type_complexity)]
    let rows: Vec<(String, Option<Uuid>, Option<Value>, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "select distinct on (art, betrieb_id) art, betrieb_id, wert, erfasst_am from estimate_input
          where person_id = $1 and jahr = $2 order by art, betrieb_id, nr desc",
    )
    .bind(person)
    .bind(jahr)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(art, betrieb_id, wert, recorded_at)| {
            Some(StoredInput {
                kind: serde_json::from_value(Value::String(art)).ok()?,
                betrieb_id,
                value: wert?,
                recorded_at,
            })
        })
        .collect())
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EstimateQuestion {
    pub code: String,
    pub text: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EstimateStep {
    pub key: String,
    pub label: String,
    pub norm: String,
    pub amount: Betrag,
}

/// An assumption the estimate is computed with, or a question that would bring it closer.
#[derive(Serialize, schemars::JsonSchema)]
pub struct EstimateNote {
    pub code: String,
    pub text: String,
    pub question: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BetriebProfit {
    pub betrieb_id: Uuid,
    pub bezeichnung: String,
    pub einkunftsart: Einkunftsart,
    /// projection, forecast, questionnaire, previous_year or full_year.
    pub basis: es::ProfitBasis,
    pub completed_months: u32,
    pub activity_months: u32,
    pub profit_year: Betrag,
    pub gewerbesteuer: Option<decuma_einkommensteuer::anlagen::Gewerbesteuer>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct IncomeTaxEstimate {
    /// Always true: an estimate from the books, never a Bescheid.
    pub is_estimate: bool,
    /// "Schätzung, kein Bescheid", in one sentence.
    pub basis: String,
    /// Payments counted up to this day: the end of the last completed month, or of the year.
    pub until: NaiveDate,
    pub betriebe: Vec<BetriebProfit>,
    /// Each step with its norm, from the Summe der Einkünfte to the tax withheld.
    pub steps: Vec<EstimateStep>,
    /// Einkommensteuer, Solidaritätszuschlag, Kirchensteuer and Gewerbesteuer of the year.
    pub total: Betrag,
    pub tax_withheld: Betrag,
    /// Spouses without an estimated Kirchensteuer: the amount of their last Bescheid as stated, not
    /// in `total` or the reserve.
    pub church_tax_last_bescheid: Option<Betrag>,
    /// The reserve beside the Vorauszahlungen, or why there is none.
    pub reserve: Option<es::Reserve>,
    pub reserve_question: Option<EstimateQuestion>,
    /// Every product rule the figure rests on, and the questions open.
    pub notes: Vec<EstimateNote>,
    /// The statements read, each with the day it was made.
    pub inputs: Vec<StoredInput>,
    /// "Anpassung der Vorauszahlungen vorbereiten" above the threshold of the Mandant.
    pub notice: Option<String>,
}

fn frage(sp: Sprache, o: decuma_einkommensteuer::Offen) -> EstimateQuestion {
    EstimateQuestion {
        code: o.code.into(),
        text: sp.pick(o.text_en, o.text).into(),
    }
}

/// The estimate of the year, or the question that withholds it; none for a later year.
pub async fn schaetzung(
    ctx: &mut Ctx,
    jahr: i32,
    schwelle: Option<Betrag>,
) -> Result<Result<Option<IncomeTaxEstimate>, EstimateQuestion>, Error> {
    let sp = ctx.sprache;
    let heute = ctx.heute();
    if heute.year() < jahr {
        return Ok(Ok(None));
    }
    let silvester = NaiveDate::from_ymd_opt(jahr, 12, 31)
        .ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?;
    // Completed months only: the running month counts neither in the profit nor in the divisor.
    let bis = if heute.year() == jahr {
        heute.with_day(1).and_then(|d| d.pred_opt()).unwrap_or(heute)
    } else {
        silvester
    };
    let Some(r) = decuma_regelwerk::gueltig_lesen(ctx, "einkommensteuer", "veranlagung", heute.min(silvester)).await?
    else {
        return Ok(Ok(None));
    };
    let par = decuma_einkommensteuer::Parameter::aus_inhalt(jahr, &r.inhalt);
    let pid = person(ctx, None).await?;
    let (joint, ehe, separat): (bool, Option<Value>, bool) = sqlx::query_as(
        "select (select count(*) from person) > 1 or exists(select 1 from est_stamm where art = 'ehe'),
                (select werte from est_stamm where art = 'ehe' limit 1),
                exists(select 1 from est_erklaerung where jahr = $1
                        and veranlagungsart in ('einzelveranlagung', 'einzelveranlagung_ehegatten'))",
    )
    .bind(jahr)
    .fetch_one(ctx.db())
    .await?;
    let inputs = stored(ctx, pid, jahr).await?;
    // A household of two: Zusammenveranlagung with the spouse's statement, when the marriage allows it
    // (§ 26 Abs. 1 EStG) and the return of the year does not choose Einzelveranlagung; else asked.
    let spouse = ehe
        .and_then(|v| serde_json::from_value::<decuma_einkommensteuer::veranlagung::Ehe>(v).ok())
        .filter(|e| joint && !separat && decuma_einkommensteuer::veranlagung::ehe_im_jahr(jahr, e))
        .and_then(|_| inputs.iter().find(|x| x.kind == InputKind::Spouse))
        .and_then(|x| serde_json::from_value::<es::Spouse>(x.value.clone()).ok());
    if joint && spouse.is_none() {
        return Ok(Err(frage(sp, es::MARRIED)));
    }
    let angabe = |k: InputKind, b: Option<Uuid>| -> Option<&Value> {
        inputs
            .iter()
            .find(|x| x.kind == k && x.betrieb_id == b)
            .map(|x| &x.value)
    };
    let gewinn_von = |v: Option<&Value>| {
        v.and_then(|v| serde_json::from_value::<Profit>(v.clone()).ok())
            .map(|p| p.profit)
    };
    #[allow(clippy::type_complexity)]
    let rows: Vec<(Uuid, String, Option<String>, Option<NaiveDate>)> = sqlx::query_as(
        "select id, bezeichnung, taetigkeitsart, taetigkeit_beginn from betrieb order by haupt desc, angelegt_am, id",
    )
    .fetch_all(ctx.db())
    .await?;
    let mut betriebe = vec![];
    let mut profits = vec![];
    let mut gewerbe = es::GewerbeFacts::default();
    for (id, bezeichnung, art, beginn) in rows {
        let fehler = |e: Error| EstimateQuestion {
            code: "estimate_profit".into(),
            text: match sp {
                Sprache::De => e.message_de.unwrap_or(e.message),
                Sprache::En => e.message,
            },
        };
        // Line 98 of the Anlage EÜR keeps booked Gewerbesteuer out of the profit (Zeile 68).
        let e = match decuma_erklaerung::euer_befehle::rechnen_bis(ctx, jahr, Some(id), Some(bis)).await {
            Ok(e) => e,
            Err(e) => return Ok(Err(fehler(e))),
        };
        let zeile = |z: u32| e.e.zeilen.get(&z).copied().unwrap_or_default();
        let vorjahr_gebucht: bool = sqlx::query_scalar(
            "select exists(select 1 from buchung where betrieb_id = $1 and extract(year from datum) = $2)",
        )
        .bind(id)
        .bind(f64::from(jahr - 1))
        .fetch_one(ctx.db())
        .await?;
        let vorjahr = if vorjahr_gebucht && beginn.is_none_or(|b| b.year() < jahr) {
            match decuma_erklaerung::euer_befehle::rechnen(ctx, jahr - 1, Some(id)).await {
                Ok(v) => v.e.zeilen.get(&v.formular.gewinn).copied(),
                Err(_) => None,
            }
        } else {
            None
        };
        let x = match es::project_profit(&es::ProfitFacts {
            year: jahr,
            today: heute,
            start: beginn,
            profit_completed: zeile(e.formular.gewinn) + e.abschreibung,
            depreciation: e.abschreibung,
            forecast: gewinn_von(angabe(InputKind::Forecast, Some(id))),
            questionnaire: gewinn_von(angabe(InputKind::Questionnaire, Some(id))),
            previous_year: vorjahr,
        }) {
            Ok(x) => x,
            Err(o) => return Ok(Err(frage(sp, o))),
        };
        let einkunftsart = match art.as_deref() {
            Some(crate::taetigkeit::GEWERBEBETRIEB) => Some(Einkunftsart::Gewerbebetrieb),
            Some(crate::taetigkeit::FREIBERUFLICH) => Some(Einkunftsart::SelbstaendigeArbeit),
            _ => None,
        };
        if einkunftsart == Some(Einkunftsart::Gewerbebetrieb) {
            let f: BusinessFacts = angabe(InputKind::Business, Some(id))
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            // Every Finanzierungsentgelt is a Betriebsausgabe: the expenses of the year bound them.
            // ponytail: before the first completed month the bound is zero; a stated sum replaces it.
            let ausgaben = if x.completed_months > 0 {
                zeile(e.formular.summe_ausgaben) * Betrag::from(x.activity_months) / Betrag::from(x.completed_months)
            } else {
                Betrag::ZERO
            };
            gewerbe.financing_upper_bound += f.financing_costs.unwrap_or(ausgaben);
            gewerbe.holdings |= f.holdings;
            gewerbe.real_estate |= f.real_estate;
        }
        let hebesatz: Option<Value> = sqlx::query_scalar(
            "select wert from abschluss_angabe where betrieb_id = $1 and jahr <= $2 and schluessel = 'hebesatz'
              order by jahr desc, erfasst_am desc limit 1",
        )
        .bind(id)
        .bind(jahr)
        .fetch_optional(ctx.db())
        .await?;
        betriebe.push(Betrieb {
            bezeichnung,
            einkunftsart,
            gewinn: x.profit,
            hebesatz: hebesatz.and_then(|v| {
                v.as_str()
                    .or(v["hebesatz"].as_str())
                    .or(v["prozent"].as_str())
                    .and_then(|x| x.parse().ok())
            }),
            ..Default::default()
        });
        profits.push((id, x));
    }
    // Church: the statement of the estimate, else the tax data of the Person.
    let church =
        match angabe(InputKind::Church, None).and_then(|v| serde_json::from_value::<ChurchFacts>(v.clone()).ok()) {
            Some(c) if !c.member => es::Church::NoMember,
            Some(c) => es::Church::Member {
                land: c.land.unwrap_or_default(),
                roman_catholic: c.roman_catholic,
                postcode: c.postcode,
            },
            None => {
                let w: Option<Value> =
                    sqlx::query_scalar("select werte from est_stamm where art = 'person' and bezug = $1")
                        .bind(pid)
                        .fetch_optional(ctx.db())
                        .await?;
                match w {
                    Some(w) if w["kirchensteuerpflichtig"] == true => match w["land"].as_str() {
                        Some(l) => es::Church::Member {
                            land: l.into(),
                            roman_catholic: None,
                            postcode: None,
                        },
                        None => es::Church::NotStated,
                    },
                    Some(_) => es::Church::NoMember,
                    None => es::Church::NotStated,
                }
            }
        };
    let children: i64 = sqlx::query_scalar("select count(*) from est_stamm where art = 'kind'")
        .fetch_one(ctx.db())
        .await?;
    let lesen = |k: InputKind| angabe(k, None).cloned();
    let input = es::EstimateInput {
        year: jahr,
        betriebe,
        other_income: es::OtherIncome {
            wages: lesen(InputKind::Wages).and_then(|v| serde_json::from_value(v).ok()),
            in_tariff: lesen(InputKind::OtherIncome)
                .and_then(|v| serde_json::from_value::<Amount>(v).ok())
                .map_or(Betrag::ZERO, |a| a.amount),
            capital_income: lesen(InputKind::CapitalIncome).and_then(|v| serde_json::from_value(v).ok()),
        },
        vorsorge: lesen(InputKind::Vorsorge).and_then(|v| serde_json::from_value(v).ok()),
        church,
        children: children as u32,
        joint,
        spouse,
        gewerbe,
    };
    let e = match es::estimate(&par, &input).map_err(|f| internal(f.to_string()))? {
        Ok(e) => e,
        Err(o) => return Ok(Err(frage(sp, o))),
    };
    // The Vorauszahlungen of the Bescheid, without its Kirchensteuer when none is estimated.
    let plan = crate::zahlungsplan::plan_lesen(ctx, jahr).await?;
    let ohne_kist = e.kirchensteuer.is_zero();
    let zeilen: Vec<_> = plan
        .zeilen
        .iter()
        .filter(|z| matches!(z.steuerart.as_str(), "einkommensteuer" | "gewerbesteuer") && z.art == "vorauszahlung")
        .collect();
    let vz: Option<Vec<es::Prepayment>> = zeilen
        .iter()
        .map(|z| {
            Some(es::Prepayment {
                due: z.faellig.or(z.gesetzlicher_tag)?,
                tax: z.steuerart.clone(),
                amount: z.betrag?
                    - if ohne_kist {
                        z.kirchensteuer.unwrap_or_default()
                    } else {
                        Betrag::ZERO
                    },
                paid: z.zustand == "bezahlt",
            })
        })
        .collect();
    // No row at all: only the person's statement that none were fixed allows a reserve.
    let keine = angabe(InputKind::Prepayments, None)
        .and_then(|v| serde_json::from_value::<Fixed>(v.clone()).ok())
        .is_some_and(|f| !f.fixed);
    let vz = if zeilen.is_empty() && !keine { None } else { vz };
    let (reserve, reserve_question) = match es::reserve(
        jahr,
        heute,
        e.festzusetzende_einkommensteuer + e.solidaritaetszuschlag + e.kirchensteuer - e.tax_withheld,
        e.gewerbesteuer,
        vz.as_deref(),
    ) {
        Ok(r) => (Some(r), None),
        Err(o) => (None, Some(frage(sp, o))),
    };
    let mut notes: Vec<decuma_einkommensteuer::Offen> = e.notes.clone();
    if let Some(r) = &reserve {
        if r.final_finanzamt <= Betrag::ZERO && r.final_gemeinde <= Betrag::ZERO {
            notes.push(es::NOTE_REDUCTION);
        }
        notes.push(es::NOTE_FURTHER);
    }
    let notice = schwelle
        .zip(reserve.as_ref())
        .filter(|(s, r)| r.final_payment.abs() > *s)
        .map(|_| {
            sp.pick(
                "The estimated tax differs from the fixed Vorauszahlungen by more than your threshold: prepare an Anpassung der Vorauszahlungen. That depends on your case.",
                "Die geschätzte Steuer weicht um mehr als deine Schwelle von den festgesetzten Vorauszahlungen ab: Anpassung der Vorauszahlungen vorbereiten. Das hängt von deinem Fall ab.",
            )
            .to_string()
        });
    Ok(Ok(Some(IncomeTaxEstimate {
        is_estimate: true,
        basis: sp.pick(es::NOTE_ESTIMATE.text_en, es::NOTE_ESTIMATE.text).into(),
        until: bis,
        betriebe: profits
            .into_iter()
            .zip(e.betriebe.iter())
            .map(|((betrieb_id, x), b)| BetriebProfit {
                betrieb_id,
                bezeichnung: b.bezeichnung.clone(),
                einkunftsart: b.einkunftsart,
                basis: x.basis,
                completed_months: x.completed_months,
                activity_months: x.activity_months,
                profit_year: b.profit_year,
                gewerbesteuer: b.gewerbesteuer.clone(),
            })
            .collect(),
        steps: e
            .steps
            .iter()
            .map(|s| EstimateStep {
                key: s.key.into(),
                label: sp.pick(s.label_en, s.label).into(),
                norm: s.norm.into(),
                amount: s.amount,
            })
            .collect(),
        total: e.total,
        tax_withheld: e.tax_withheld,
        church_tax_last_bescheid: e.church_tax_last_bescheid,
        reserve,
        reserve_question,
        notes: notes
            .into_iter()
            .filter(|n| n.code != es::NOTE_ESTIMATE.code)
            .map(|n| EstimateNote {
                code: n.code.into(),
                text: sp.pick(n.text_en, n.text).into(),
                question: n.art == decuma_einkommensteuer::OffenArt::Rueckfrage,
            })
            .collect(),
        inputs,
        notice,
    })))
}
