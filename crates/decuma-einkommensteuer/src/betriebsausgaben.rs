//! Betriebsausgaben with limits of a natürliche Person with a Betrieb (Einnahmenüberschussrechnung):
//! home office (kb `einkommensteuer/arbeitszimmer-und-tagespauschale.md`), the car of an
//! Einzelunternehmer (kb `einkommensteuer/kfz-nutzung-einzelunternehmer.md`) and the other limits
//! of § 4 Abs. 5 and § 12 EStG (kb `einkommensteuer/betriebsausgaben-abzugsbeschraenkungen.md`).
//!
//! Pure functions over the person's statements and the rule data (`einkommensteuer
//! betriebsausgaben` plus the entry `arbeitnehmer` of `einkommensteuer veranlagung`, read as one
//! [`Parameter`]). Whether a room is the Mittelpunkt, the business use of a car, the assignment to
//! gewillkürtes Betriebsvermögen, typical work clothing: always a statement of the person, never
//! decided here. A missing statement or a point the rules leave open is an [`Offen`] of kind
//! Rückfrage; the part it touches is not computed.

use chrono::{Datelike, Months, NaiveDate, NaiveDateTime};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};

use crate::abzuege::entfernungspauschale;
use crate::{Fehlt, Offen, OffenArt, Parameter, cent, dec, offen};

const Z: Decimal = Decimal::ZERO;
const HUNDERT: Decimal = Decimal::ONE_HUNDRED;

fn rueckfrage(code: &'static str, de: &'static str, en: &'static str) -> Offen {
    offen(code, OffenArt::Rueckfrage, de, en)
}

// --- Home office --------------------------------------------------------------------------------

/// What the room is, as the person states it (BMF vom 15.08.2023 Rn. 3 to 6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Room {
    /// No room of its own: a desk somewhere or no place at all.
    #[default]
    None,
    /// A corner of a room also used privately (Arbeitsecke).
    Arbeitsecke,
    /// A separate room used (nearly) only for the business (häusliches Arbeitszimmer).
    Arbeitszimmer,
    /// A room that is no office by its furnishing and function (store, workshop, practice).
    Betriebsraum,
}

/// Whether the Arbeitszimmer is the Mittelpunkt of the whole professional activity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Center {
    #[default]
    Unknown,
    No,
    /// The whole year.
    Yes,
    /// From this day to the end of the year.
    From(NaiveDate),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HomeOfficeChoice {
    ActualCosts,
    Jahrespauschale,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct HomeOffice {
    pub year: i32,
    pub room: Room,
    pub center: Center,
    pub choice: Option<HomeOfficeChoice>,
    /// Costs of the room booked as expenses of the year (rent share, energy, AfA, interest,
    /// furnishing of the room).
    pub booked_costs: Decimal,
    /// The share computed from the area instead: (area of the room, living area including the room,
    /// costs of the flat in the year), BMF Rn. 9.
    pub area: Option<(Decimal, Decimal, Decimal)>,
    /// Actual costs of the period with Mittelpunkt when it covers part of the year only.
    pub costs_center_period: Option<Decimal>,
    /// Costs of the flat paid privately and never booked (asked how to declare them).
    pub private_unbooked_costs: Decimal,
    /// Recorded days with the work mostly at home and no erste Tätigkeitsstätte visited, in the
    /// months without Mittelpunkt.
    pub days: i64,
    /// Days recorded in months for which room costs or the Jahrespauschale are claimed.
    pub days_in_center_months: i64,
    /// Days also worked away, counted only when no other workplace is available permanently.
    pub days_also_away: i64,
    pub no_other_workplace: bool,
    /// Days in a flat whose Unterkunftskosten are deductible (doppelte Haushaltsführung): none.
    pub days_second_home: i64,
    /// Days of a person with an own Betriebsstätte outside on which she briefly visited it.
    pub days_brief_visit_betriebsstaette: i64,
    /// Tagespauschale of the same person already claimed for other activities (employment, another
    /// Betrieb) in the year: the cap applies once per person.
    pub claimed_elsewhere: Decimal,
    /// Of `days`, those on which another activity of the person (employment, another Betrieb) was
    /// also done at home: the Tagespauschale of such a day exists once (BMF Rn. 29).
    pub days_shared: i64,
    /// How many of the shared days the person assigns to this activity (split or wholly, BMF Rn. 36);
    /// None: not stated, asked.
    pub days_shared_assigned: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, schemars::JsonSchema)]
pub struct HomeOfficeResult {
    /// Zeile 66 "abziehbar": room costs or the Jahrespauschale; None: the line stays empty.
    pub room_deductible: Option<Decimal>,
    /// Zeile 66 "nicht abziehbar": actual costs not deducted.
    pub room_not_deductible: Option<Decimal>,
    pub area_share_percent: Option<Decimal>,
    pub full_months_without_center: u32,
    pub days_counted: i64,
    /// Days times the Tagespauschale before the cap.
    pub tagespauschale_computed: Decimal,
    /// Zeile 67.
    pub tagespauschale: Option<Decimal>,
    /// Above the cap: computed but not deductible.
    pub tagespauschale_not_deductible: Decimal,
    pub days_not_deductible: i64,
    /// Days of the Mittelpunkt period that do not count.
    pub days_excluded: i64,
    pub jahrespauschale_possible: bool,
    pub questions: Vec<Offen>,
}

/// Refusals of the engine: a combination the law excludes.
#[derive(Debug)]
pub enum Refused {
    Rule(Fehlt),
    /// Code, English, German.
    Combination(&'static str, &'static str, &'static str),
}

impl From<Fehlt> for Refused {
    fn from(f: Fehlt) -> Self {
        Refused::Rule(f)
    }
}

/// Zeilen 66 and 67 (§ 4 Abs. 5 Satz 1 Nr. 6b and 6c EStG; BMF vom 15.08.2023).
pub fn home_office(p: &Parameter, h: &HomeOffice) -> Result<HomeOfficeResult, Refused> {
    let rate = p.d("arbeitnehmer", "tagespauschale")?;
    let cap = p.d("arbeitnehmer", "tagespauschale_hoechstens")?;
    let jp = p.d("arbeitszimmer", "jahrespauschale")?;
    let mut r = HomeOfficeResult::default();
    let ist_zimmer = h.room == Room::Arbeitszimmer;
    // Full calendar months without Mittelpunkt (§ 4 Abs. 5 Satz 1 Nr. 6b Satz 4 EStG): a month
    // that starts with the Mittelpunkt counts as one with it, a partly covered month too (BMF Rn. 21).
    let center = if ist_zimmer { h.center } else { Center::No };
    let ohne = match center {
        Center::Yes => 0,
        Center::From(d) if d.year() == h.year => d.month() - 1,
        Center::From(d) if d.year() < h.year => 0,
        _ => 12,
    };
    r.full_months_without_center = ohne;
    r.jahrespauschale_possible = ist_zimmer;
    if h.room == Room::Betriebsraum {
        r.questions.push(rueckfrage(
            "home_office_betriebsraum",
            "Ein Raum, der nach Ausstattung und Funktion kein Büro ist, fällt nicht unter die Regeln für das Arbeitszimmer. Gib an, in welcher Zeile der Anlage EÜR die anteiligen Kosten stehen sollen.",
            "A room that is no office by its furnishing and function is not subject to the rules for a home office. State the line of the Anlage EÜR for its share of the costs.",
        ));
    }
    if h.private_unbooked_costs > Z && center == Center::No {
        r.questions.push(rueckfrage(
            "home_office_private_costs",
            "Kosten der Wohnung, die du privat gezahlt und nie als Betriebsausgabe gebucht hast: Gib an, ob sie in der Anlage EÜR als nicht abziehbar erscheinen sollen.",
            "Costs of the flat paid privately and never booked: state whether they appear in the Anlage EÜR as not deductible.",
        ));
    }
    if h.days_brief_visit_betriebsstaette > 0 {
        r.questions.push(rueckfrage(
            "home_office_brief_visit",
            "Tage, an denen du überwiegend zu Hause gearbeitet, aber kurz deine eigene Betriebsstätte aufgesucht hast: Gib an, ob sie für die Tagespauschale zählen.",
            "Days mostly worked at home with a brief visit of your own Betriebsstätte: state whether they count for the Tagespauschale.",
        ));
    }
    let kosten = match h.area {
        Some((raum, wohnung, k)) if wohnung > Z => {
            let anteil = raum / wohnung;
            r.area_share_percent = Some((anteil * HUNDERT).normalize());
            cent(k * anteil)
        }
        _ => h.booked_costs,
    };
    if ist_zimmer {
        match center {
            Center::Unknown => {
                r.questions.push(rueckfrage(
                    "home_office_center",
                    "Ein eigener Raum allein reicht nicht. Raumkosten sind nur abziehbar, wenn dort der qualitative Schwerpunkt deiner gesamten Tätigkeit liegt. Gib an, ob das Arbeitszimmer der Mittelpunkt deiner gesamten betrieblichen und beruflichen Betätigung ist, und ab wann.",
                    "A room of its own is not enough. Room costs are deductible only where the qualitative focus of your whole activity lies. State whether the room is the Mittelpunkt of your whole professional activity, and from when.",
                ));
            }
            Center::No => {
                if kosten > Z {
                    r.room_not_deductible = Some(kosten);
                }
            }
            Center::Yes | Center::From(_) => match h.choice {
                None => r.questions.push(rueckfrage(
                    "home_office_choice",
                    "Das Arbeitszimmer ist der Mittelpunkt: Wähle für das ganze Jahr die tatsächlichen Kosten oder die Jahrespauschale.",
                    "The room is the Mittelpunkt: choose the actual costs or the Jahrespauschale for the whole year.",
                )),
                Some(HomeOfficeChoice::Jahrespauschale) => {
                    r.room_deductible = Some(cent(jp * dec(i64::from(12 - ohne)) / dec(12)));
                    r.room_not_deductible = Some(kosten);
                }
                Some(HomeOfficeChoice::ActualCosts) if ohne > 0 && h.costs_center_period.is_some() => {
                    let k = h.costs_center_period.unwrap_or(Z).min(kosten);
                    r.room_deductible = Some(k);
                    r.room_not_deductible = Some(kosten - k);
                }
                Some(HomeOfficeChoice::ActualCosts) if ohne > 0 => r.questions.push(rueckfrage(
                    "home_office_costs_part_year",
                    "Das Arbeitszimmer ist nur für einen Teil des Jahres der Mittelpunkt: Gib die Kosten dieses Zeitraums an.",
                    "The room is the Mittelpunkt for part of the year only: state the costs of that period.",
                )),
                Some(HomeOfficeChoice::ActualCosts) => {
                    r.room_deductible = Some(kosten);
                    r.room_not_deductible = Some(Z);
                }
            },
        }
    }
    let ganzjaehrig = ist_zimmer && center == Center::Yes;
    if h.days_in_center_months > 0 && ganzjaehrig && r.room_deductible.is_some() {
        return Err(Refused::Combination(
            "home_office_combination",
            "the Mittelpunkt covers the whole year: no Tagespauschale for days of a period with room costs or the Jahrespauschale (§ 4 Abs. 5 Satz 1 Nr. 6c Satz 3 EStG)",
            "Das Arbeitszimmer ist das ganze Jahr Mittelpunkt: Für Tage eines Zeitraums mit Raumkosten oder Jahrespauschale gibt es keine Tagespauschale (§ 4 Abs. 5 Satz 1 Nr. 6c Satz 3 EStG).",
        ));
    }
    // Days of months with room costs or the Jahrespauschale never count (Nr. 6c Satz 3, BMF Rn. 39).
    r.days_excluded = h.days_in_center_months;
    // Shared days (kb, "mehrere Tätigkeiten"): the person assigns them, no fixed order; until then
    // only the days of this activity alone count, also below the cap.
    let geteilt = h.days_shared.clamp(0, h.days.max(0));
    let zugeordnet = match h.days_shared_assigned {
        Some(x) => x.clamp(0, geteilt),
        None if geteilt > 0 => {
            r.questions.push(rueckfrage(
                "home_office_shared_days",
                "An einigen Tagen hast du zu Hause auch für eine andere Tätigkeit gearbeitet. Die Tagespauschale gibt es je Tag nur einmal: Gib an, wie viele dieser Tage du dieser Tätigkeit zuordnest (aufgeteilt nach deinem Anteil oder ganz einer Tätigkeit). Bis dahin zählen nur die Tage mit dieser Tätigkeit allein.",
                "On some days you also worked at home for another activity. The Tagespauschale exists once per day: state how many of these days you assign to this activity (split by your share or wholly to one activity). Until then only the days of this activity alone count.",
            ));
            0
        }
        None => 0,
    };
    let tage =
        h.days - geteilt + zugeordnet + if h.no_other_workplace { h.days_also_away } else { 0 } - h.days_second_home;
    let tage = tage.max(0);
    r.days_counted = tage;
    r.tagespauschale_computed = dec(tage) * rate;
    if tage > 0 {
        let frei = (cap - h.claimed_elsewhere).max(Z);
        let ab = r.tagespauschale_computed.min(frei);
        r.tagespauschale = Some(ab);
        r.tagespauschale_not_deductible = r.tagespauschale_computed - ab;
        // Whole days above the cap (a partly used day counts as deductible).
        r.days_not_deductible = ((r.tagespauschale_not_deductible / rate).floor())
            .try_into()
            .unwrap_or(0);
    }
    Ok(r)
}

// Source: kb arbeitszimmer-und-tagespauschale.md, "Folgen für die Software", Tagespauschale bei
// Anstellung und Betrieb.
/// The home-office days of one person with an employment and a Betrieb, as one input per year (BMF
/// vom 15.08.2023 Rn. 29): days of one activity alone, shared days and how the person assigns them.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct DaysSplit {
    pub only_employment: i64,
    pub only_business: i64,
    pub shared: i64,
    /// (to the Betrieb, to the employment); None: not assigned yet.
    pub assigned: Option<(i64, i64)>,
    /// The answer to the question above the cap: the side whose days are cut.
    #[serde(default)]
    pub cut: Option<CutSide>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CutSide {
    Employment,
    Business,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct DaysSplitResult {
    pub days_anlage_n: i64,
    pub days_euer: i64,
    /// Both sides before the cap.
    pub total: Decimal,
    /// None while a question is open: no Tagespauschale on either side.
    pub anlage_n: Option<Decimal>,
    pub euer: Option<Decimal>,
    pub questions: Vec<Offen>,
}

/// Both sides of the Tagespauschale from the one input: the Anlage N days follow from it; above the
/// cap for the person the side to cut is asked, and neither side is set until the answer.
pub fn days_split(p: &Parameter, x: &DaysSplit) -> Result<DaysSplitResult, Fehlt> {
    let rate = p.d("arbeitnehmer", "tagespauschale")?;
    let cap = p.d("arbeitnehmer", "tagespauschale_hoechstens")?;
    let mut r = DaysSplitResult {
        days_anlage_n: x.only_employment,
        days_euer: x.only_business,
        total: Z,
        anlage_n: None,
        euer: None,
        questions: vec![],
    };
    match x.assigned.filter(|(b, a)| b + a == x.shared && *b >= 0 && *a >= 0) {
        Some((b, a)) => {
            r.days_euer += b;
            r.days_anlage_n += a;
        }
        None if x.shared > 0 => {
            r.questions.push(rueckfrage(
                "home_office_shared_days",
                "Die Tagespauschale gibt es je Tag nur einmal: Gib an, wie viele der Tage mit beiden Tätigkeiten du dem Betrieb und wie viele der Anstellung zuordnest.",
                "The Tagespauschale exists once per day: state how many of the days with both activities you assign to the Betrieb and how many to the employment.",
            ));
            return Ok(r);
        }
        None => {}
    }
    r.total = dec(r.days_anlage_n + r.days_euer) * rate;
    // Answered: the side the person named loses the days above the cap (BMF Rn. 29: once per day);
    // where it has fewer, the rest is cut on the other side (est-az-015 Nr. 3).
    if r.total > cap
        && let Some(side) = x.cut
    {
        let ueber = ((r.total - cap) / rate).ceil().to_i64().unwrap_or(0);
        let (genannt, andere) = match side {
            CutSide::Employment => (&mut r.days_anlage_n, &mut r.days_euer),
            CutSide::Business => (&mut r.days_euer, &mut r.days_anlage_n),
        };
        let weg = ueber.min(*genannt).max(0);
        *genannt -= weg;
        *andere = (*andere - (ueber - weg)).max(0);
    }
    if dec(r.days_anlage_n + r.days_euer) * rate > cap {
        r.questions.push(rueckfrage(
            "home_office_cap_side",
            "Zusammen liegen die Tagespauschalen über dem Höchstbetrag je Person. Gib an, auf welcher Seite (Anstellung oder Betrieb) gekürzt wird; bis dahin wird auf keiner Seite eine Tagespauschale angesetzt.",
            "Together the Tagespauschalen exceed the cap per person. State on which side (employment or Betrieb) they are cut; until then no Tagespauschale is set on either side.",
        ));
        return Ok(r);
    }
    r.anlage_n = Some(dec(r.days_anlage_n) * rate);
    r.euer = Some(dec(r.days_euer) * rate);
    Ok(r)
}

// --- Car ----------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Drive {
    #[default]
    Combustion,
    /// Without CO2 emission.
    Electric,
    /// Externally chargeable hybrid.
    Hybrid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CarMethod {
    OnePercent,
    Fahrtenbuch,
}

/// The assignment the person documented for a use of 10 to 50 percent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Assignment {
    /// Gewillkürtes Betriebsvermögen, dedication documented.
    Gewillkuert,
    Privatvermoegen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssetClass {
    NotwendigesBetriebsvermoegen,
    GewillkuertesBetriebsvermoegen,
    /// 10 to 50 percent without a stated assignment.
    Asked,
    Privatvermoegen,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Car {
    pub year: i32,
    /// Business use in percent, including the ways to the Betriebsstätte (person's statement).
    pub business_use_percent: Option<Decimal>,
    pub assignment: Option<Assignment>,
    /// Assigned to gewillkürtes Betriebsvermögen in an earlier year (stays after a drop below 10).
    pub assigned_earlier: bool,
    pub method: Option<CarMethod>,
    pub drive: Drive,
    pub acquired: Option<NaiveDate>,
    /// The day the car left the Betriebsvermögen (sold, withdrawn), if in the year.
    #[serde(default)]
    pub disposed: Option<NaiveDate>,
    /// Gross list price at first registration, with Umsatzsteuer.
    pub list_price: Decimal,
    pub special_equipment: Decimal,
    /// The list price used, stated by the person where the fraction is not computed.
    pub list_price_used: Option<Decimal>,
    pub co2_g_per_km: Option<Decimal>,
    pub electric_range_km: Option<Decimal>,
    /// Full months in the Betriebsvermögen in the year; None: from the acquisition date.
    pub months: Option<u32>,
    /// One-way distance to the erste Betriebsstätte in full km and the days driven there.
    pub distance_km: i64,
    pub commute_days: i64,
    /// Total costs of the car in the year (Zeilen 69 to 71, its AfA and interest).
    pub total_costs: Decimal,
    /// Fahrtenbuch: total, private and Wohnung-Betriebsstätte kilometres.
    pub logbook_km: Option<(i64, i64, i64)>,
    /// A car in Privatvermögen: kilometres driven on business trips.
    pub business_km: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct CarResult {
    pub asset_class: AssetClass,
    pub fraction: Option<&'static str>,
    pub list_price_used: Option<Decimal>,
    pub months: u32,
    /// Zeile 20: private use (1 percent, Fahrtenbuch share or share of the costs).
    pub private_use: Option<Decimal>,
    /// The Entnahme per month of the 1 percent rule (before a Kostendeckelung).
    pub private_use_month: Option<Decimal>,
    /// Zeile 72: a car in Privatvermögen on business trips.
    pub private_car_trips: Option<Decimal>,
    /// Zeile 73: the ways to the Betriebsstätte (deducted).
    pub commute_costs: Option<Decimal>,
    /// Zeile 74: Entfernungspauschale (added).
    pub entfernungspauschale: Option<Decimal>,
    pub cost_cap: bool,
    /// Zeile 73 minus Zeile 74: not deductible for the ways.
    pub commute_not_deductible: Option<Decimal>,
    pub withdrawal_of_car: bool,
    pub questions: Vec<Offen>,
}

/// Rounded down to full hundreds (BMF vom 18.11.2009 Rdnr. 10).
fn hunderter(x: Decimal, auf: Decimal) -> Decimal {
    (x / auf).floor() * auf
}

fn datum(v: &serde_json::Value, k: &str) -> Option<NaiveDate> {
    v[k].as_str()?.parse().ok()
}

fn zahl(v: &serde_json::Value, k: &str) -> Option<Decimal> {
    v[k].as_str()?.parse().ok()
}

/// The fraction of the list price: (factor, label), or an open point.
fn bruchteil(p: &Parameter, c: &Car) -> Result<Result<(Decimal, &'static str), Offen>, Fehlt> {
    if c.drive == Drive::Combustion {
        return Ok(Ok((Decimal::ONE, "keiner")));
    }
    let Some(tag) = c.acquired else {
        return Ok(Err(rueckfrage(
            "car_acquired",
            "Gib das Anschaffungsdatum des Fahrzeugs an.",
            "State the day the car was acquired.",
        )));
    };
    let preis = c.list_price + c.special_equipment;
    let im =
        |e: &serde_json::Value| datum(e, "ab").is_some_and(|a| a <= tag) && datum(e, "bis").is_some_and(|b| tag <= b);
    let viertel = p.wert("kfz_bruchteil", "viertel")?;
    if c.drive == Drive::Electric
        && let Some(e) = viertel.as_array().into_iter().flatten().find(|e| im(e))
    {
        match zahl(e, "hoechstens") {
            None => {
                return Ok(Err(rueckfrage(
                    "car_fraction_price_limit",
                    "Für ein Elektrofahrzeug, das in diesem Zeitraum angeschafft wurde, hängt der Ansatz zu einem Viertel von einer Preisgrenze ab, die für diesen Fall nicht berechnet wird. Gib den angesetzten Listenpreis an.",
                    "For an electric car acquired in this period the quarter depends on a price limit that is not computed for this case. State the list price used.",
                )));
            }
            Some(h) if preis <= h => return Ok(Ok((Decimal::new(25, 2), "ein Viertel"))),
            _ => {}
        }
    }
    let haelfte = p.wert("kfz_bruchteil", "haelfte")?;
    if let Some(e) = haelfte.as_array().into_iter().flatten().find(|e| im(e)) {
        let co2 = c
            .co2_g_per_km
            .unwrap_or(if c.drive == Drive::Electric { Z } else { Decimal::MAX });
        let ok = match (zahl(e, "co2"), zahl(e, "reichweite")) {
            // Nr. 2 (2019 to 2021) names the hybrid's conditions only by § 3 Abs. 2 EmoG, which the
            // rule data do not quantify: an electric car only; a hybrid is not decided (est-offen-026).
            (None, None) => c.drive == Drive::Electric,
            (g, r) => g.is_some_and(|g| co2 <= g) || r.is_some_and(|r| c.electric_range_km.is_some_and(|x| x >= r)),
        };
        if ok {
            return Ok(Ok((
                Decimal::new(5, 1),
                match e["nummer"].as_str() {
                    Some("2") => "die Hälfte (Nr. 2)",
                    Some("4") => "die Hälfte (Nr. 4)",
                    _ => "die Hälfte (Nr. 5)",
                },
            )));
        }
    }
    if tag < NaiveDate::from_ymd_opt(2023, 1, 1).unwrap_or_default() {
        // § 6 Abs. 1 Nr. 4 Satz 2 Nr. 1 EStG (battery deduction per kWh, capped per year of
        // acquisition) is not computed, and the full list price is not used either (est-offen-026).
        return Ok(Err(rueckfrage(
            "car_battery_deduction",
            "Für ein Elektro- oder Hybridfahrzeug, das vor 2023 angeschafft wurde, mindert sich der Listenpreis um einen Abschlag für die Batterie. Decuma rechnet diesen Abschlag nicht. Gib den Listenpreis nach Abschlag an, den du angesetzt hast, oder führe ein Fahrtenbuch.",
            "For an electric or hybrid car acquired before 2023 the list price is reduced for the battery. Decuma does not compute this reduction. State the list price after the reduction you used, or keep a Fahrtenbuch.",
        )));
    }
    Ok(Ok((Decimal::ONE, "keiner")))
}

/// Zuordnung of a movable asset by its business use (R 4.2 Abs. 1 Satz 4 to 6 EStR).
pub fn asset_class(p: &Parameter, prozent: Decimal, a: Option<Assignment>) -> Result<AssetClass, Fehlt> {
    Ok(if prozent > p.d("nutzung", "notwendig_ueber")? {
        AssetClass::NotwendigesBetriebsvermoegen
    } else if prozent < p.d("nutzung", "gewillkuert_ab")? {
        AssetClass::Privatvermoegen
    } else {
        match a {
            Some(Assignment::Gewillkuert) => AssetClass::GewillkuertesBetriebsvermoegen,
            Some(Assignment::Privatvermoegen) => AssetClass::Privatvermoegen,
            None => AssetClass::Asked,
        }
    })
}

/// The Umsatzsteuer allows the assignment to the company from 10 percent (§ 15 Abs. 1 Satz 2 UStG),
/// independent of the Ertragsteuer.
pub fn vat_assignment_allowed(p: &Parameter, prozent: Decimal) -> Result<bool, Fehlt> {
    Ok(prozent >= p.d("nutzung", "umsatzsteuer_ab")?)
}

/// Zeilen 20 and 72 to 74 of a car (§ 6 Abs. 1 Nr. 4, § 4 Abs. 5 Satz 1 Nr. 6 EStG; BMF vom
/// 18.11.2009). Refuses the 1 percent rule at a business use of 50 percent or less.
pub fn car(p: &Parameter, c: &Car) -> Result<CarResult, Refused> {
    let k = |f| p.d("kfz", f);
    let mut r = CarResult {
        asset_class: AssetClass::Asked,
        fraction: None,
        list_price_used: None,
        months: 0,
        private_use: None,
        private_use_month: None,
        private_car_trips: None,
        commute_costs: None,
        entfernungspauschale: None,
        cost_cap: false,
        commute_not_deductible: None,
        withdrawal_of_car: false,
        questions: vec![],
    };
    let Some(prozent) = c.business_use_percent else {
        r.questions.push(rueckfrage(
            "car_business_use",
            "Gib den betrieblichen Anteil an der Nutzung des Fahrzeugs in Prozent an, einschließlich der Fahrten zwischen Wohnung und Betriebsstätte.",
            "State the business share of the car's use in percent, including the ways between home and Betriebsstätte.",
        ));
        return Ok(r);
    };
    let pauschale = || -> Result<Option<Decimal>, Fehlt> {
        Ok((c.commute_days > 0 && c.distance_km > 0)
            .then(|| entfernungspauschale(p, c.distance_km, c.commute_days, true))
            .transpose()?
            .map(cent))
    };
    r.asset_class = asset_class(p, prozent, c.assignment)?;
    // A car assigned earlier stays in the Betriebsvermögen when its use drops (H 4.2 (1) EStH).
    if c.assigned_earlier && r.asset_class != AssetClass::NotwendigesBetriebsvermoegen {
        r.asset_class = AssetClass::GewillkuertesBetriebsvermoegen;
    }
    let mehr_als_haelfte = r.asset_class == AssetClass::NotwendigesBetriebsvermoegen;
    if c.method == Some(CarMethod::OnePercent) && !mehr_als_haelfte {
        return Err(Refused::Combination(
            "car_one_percent_not_allowed",
            "the 1 percent rule applies only to a business use of more than 50 percent; the private share of the actual total costs is used instead",
            "Die 1-Prozent-Regel gilt nur bei mehr als 50 Prozent betrieblicher Nutzung; angesetzt wird der private Anteil an den tatsächlichen Gesamtkosten.",
        ));
    }
    match r.asset_class {
        AssetClass::Asked => {
            r.questions.push(rueckfrage(
                "car_assignment",
                "Das Fahrzeug wird zu 10 bis 50 Prozent betrieblich genutzt: Gib an, ob du es dem Betriebsvermögen gewidmet hast (mit dokumentierter Widmung) oder ob es Privatvermögen bleibt.",
                "The car is used 10 to 50 percent for the business: state whether you dedicated it to the Betriebsvermögen (documented) or it stays in Privatvermögen.",
            ));
            return Ok(r);
        }
        AssetClass::Privatvermoegen => {
            if c.business_km > 0 {
                r.private_car_trips = Some(cent(dec(c.business_km) * k("kilometersatz_pkw")?));
            }
            r.entfernungspauschale = pauschale()?;
            return Ok(r);
        }
        AssetClass::GewillkuertesBetriebsvermoegen => {
            if c.total_costs > Z {
                r.private_use = Some(cent(c.total_costs * (HUNDERT - prozent) / HUNDERT));
            }
            return Ok(r);
        }
        AssetClass::NotwendigesBetriebsvermoegen => {}
    }
    let Some(methode) = c.method else {
        r.questions.push(rueckfrage(
            "car_method",
            "Wähle für das Wirtschaftsjahr die 1-Prozent-Regel oder das Fahrtenbuch.",
            "Choose the 1 percent rule or the Fahrtenbuch for the Wirtschaftsjahr.",
        ));
        return Ok(r);
    };
    r.entfernungspauschale = pauschale()?;
    if methode == CarMethod::Fahrtenbuch {
        let Some((gesamt, privat, wege)) = c.logbook_km.filter(|x| x.0 > 0) else {
            r.questions.push(rueckfrage(
                "car_logbook_km",
                "Gib aus dem Fahrtenbuch die gesamten, die privaten und die Kilometer zwischen Wohnung und Betriebsstätte an.",
                "State from the Fahrtenbuch the total, the private and the home-to-Betriebsstätte kilometres.",
            ));
            return Ok(r);
        };
        r.private_use = Some(cent(c.total_costs * dec(privat) / dec(gesamt)));
        if wege > 0 {
            r.commute_costs = Some(cent(c.total_costs * dec(wege) / dec(gesamt)));
        }
    } else {
        // Full months from the acquisition to the end of the year or the day the car left; a month
        // begun or ended inside is asked (est-offen-023).
        let ende = match c.disposed {
            None => Some(12),
            Some(d) if d.year() > c.year => Some(12),
            Some(d) if d.year() == c.year && d.succ_opt().is_some_and(|n| n.day() == 1) => Some(d.month()),
            Some(_) => None,
        };
        let beginn = match c.acquired {
            None => Some(1),
            Some(a) if a.year() < c.year => Some(1),
            Some(a) if a.year() == c.year && a.day() == 1 => Some(a.month()),
            Some(_) => None,
        };
        let monate = match (c.months, beginn, ende) {
            (Some(m), _, _) => m,
            (None, Some(b), Some(e)) if e >= b => e + 1 - b,
            _ => {
                r.questions.push(rueckfrage(
                    "car_months",
                    "Das Fahrzeug kam im Laufe eines Monats in den Betrieb: Gib die Zahl der Monate an, für die die private Nutzung angesetzt wird.",
                    "The car came into the business during a month: state the number of months the private use is counted for.",
                ));
                return Ok(r);
            }
        };
        r.months = monate;
        if c.list_price.is_zero() && c.list_price_used.is_none() {
            r.questions.push(rueckfrage(
                "car_list_price",
                "Gib den inländischen Bruttolistenpreis bei Erstzulassung samt Sonderausstattung an.",
                "State the gross list price at first registration in Germany, with special equipment.",
            ));
            return Ok(r);
        }
        let lp = match c.list_price_used {
            Some(x) => hunderter(x, k("listenpreis_runden_auf")?),
            None => {
                let (f, label) = match bruchteil(p, c)? {
                    Ok(x) => x,
                    Err(o) => {
                        r.questions.push(o);
                        return Ok(r);
                    }
                };
                r.fraction = Some(label);
                hunderter((c.list_price + c.special_equipment) * f, k("listenpreis_runden_auf")?)
            }
        };
        r.list_price_used = Some(lp);
        let monat = cent(lp * k("privatnutzung_monat")?);
        r.private_use_month = Some(monat);
        r.private_use = Some(monat * dec(i64::from(monate)));
        if c.distance_km > 0 {
            r.commute_costs = Some(cent(
                lp * k("wege_monat_km")? * dec(c.distance_km) * dec(i64::from(monate)),
            ));
        }
        // Kostendeckelung (BMF Rdnr. 18, 20; Anleitung zu Zeile 20): 1 percent value and ways at most
        // the total costs; the Entfernungspauschale stays deductible.
        let wege = r.commute_costs.unwrap_or(Z);
        if c.total_costs > Z && r.private_use.unwrap_or(Z) + wege > c.total_costs {
            r.cost_cap = true;
            r.private_use = Some((c.total_costs - wege).max(Z));
        }
    }
    if let Some(w) = r.commute_costs {
        r.commute_not_deductible = Some((w - r.entfernungspauschale.unwrap_or(Z)).max(Z));
    }
    Ok(r)
}

/// The monthly Buchung of the private use under the 1 percent rule (Abschnitt 15.23 Abs. 5 Satz 4 Nr. 1
/// Buchst. a UStAE; kb gemischte-nutzung-und-unentgeltliche-wertabgabe.md, "Monatsbuchung"): the share
/// with Vorsteuer at the general rate, the rest without Umsatzsteuer; the Entnahme is their sum with
/// the tax.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct PrivateUseBooking {
    pub with_vat: Decimal,
    pub vat: Decimal,
    pub without_vat: Decimal,
    pub entnahme: Decimal,
}

/// The monthly Buchung of a computed car, or the question where the simplification does not hold
/// (electric or hybrid fraction, Kostendeckelung, acquired without Vorsteuer, Fahrtenbuch, business
/// use of 50 percent or less).
pub fn private_use_booking(
    p: &Parameter,
    c: &Car,
    r: &CarResult,
    vorsteuer_bei_anschaffung: bool,
) -> Result<Result<PrivateUseBooking, Offen>, Fehlt> {
    let geht = c.method == Some(CarMethod::OnePercent)
        && r.asset_class == AssetClass::NotwendigesBetriebsvermoegen
        && r.fraction == Some("keiner")
        && !r.cost_cap
        && vorsteuer_bei_anschaffung;
    let Some(monat) = r.private_use_month.filter(|_| geht) else {
        return Ok(Err(rueckfrage(
            "car_private_use_booking",
            "Für dieses Fahrzeug bucht Decuma die private Nutzung nicht monatlich: der 1-Prozent-Wert ist hier nicht die Bemessungsgrundlage der Umsatzsteuer (Bruchteil des Listenpreises, Kostendeckelung, Anschaffung ohne Vorsteuer, Fahrtenbuch oder Nutzung bis 50 Prozent). Gib die Bemessungsgrundlage der unentgeltlichen Wertabgabe an.",
            "Decuma does not book the private use of this car monthly: the 1 percent value is not the base of the Umsatzsteuer here (fraction of the list price, Kostendeckelung, acquired without Vorsteuer, Fahrtenbuch or use up to 50 percent). State the base of the unentgeltliche Wertabgabe.",
        )));
    };
    let ohne = cent(monat * p.d("kfz_wertabgabe", "ohne_vorsteuer_abschlag")?);
    let mit = monat - ohne;
    let vat = cent(mit * p.d("kfz_wertabgabe", "umsatzsteuer_satz")?);
    Ok(Ok(PrivateUseBooking {
        with_vat: mit,
        vat,
        without_vat: ohne,
        entnahme: mit + vat + ohne,
    }))
}

/// Zeile 20 when the private use is booked per month (est-kfz-019; kb kfz-nutzung-einzelunternehmer.md,
/// "Zeile 20 bei Monatsbuchung"): the year's value by the months in the Betriebsvermögen contains the
/// booked months, the rest is added, nothing twice; months not booked are named with the Umsatzsteuer
/// they still lack; more booked than the year's value proposes the Storno of the months outside and asks.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct PrivateUseYear {
    pub year_value: Decimal,
    pub booked: Decimal,
    /// Added to Zeile 20 beside the booked amount.
    pub added: Decimal,
    pub line_20: Decimal,
    /// Months (1 to 12) in the Betriebsvermögen without a Buchung: proposed for booking.
    pub missing: Vec<u32>,
    pub missing_vat: Decimal,
    /// Booked months outside the Betriebsvermögen: their Storno is proposed.
    pub extra: Vec<u32>,
    pub extra_vat: Decimal,
    pub question: Option<Offen>,
}

pub fn private_use_year(
    year_value: Decimal,
    booked: Decimal,
    months: &[u32],
    booked_months: &[u32],
    b: &PrivateUseBooking,
) -> PrivateUseYear {
    let missing: Vec<u32> = months.iter().copied().filter(|m| !booked_months.contains(m)).collect();
    let extra: Vec<u32> = booked_months.iter().copied().filter(|m| !months.contains(m)).collect();
    let n = |v: &[u32]| Decimal::from(v.len() as u32) * b.vat;
    PrivateUseYear {
        year_value,
        booked,
        added: (year_value - booked).max(Z),
        line_20: year_value.max(booked),
        missing_vat: n(&missing),
        extra_vat: n(&extra),
        question: (booked > year_value).then(|| rueckfrage(
            "car_private_use_booked_above_value",
            "Für das Jahr ist mehr private Nutzung gebucht als ihr Wert nach den Monaten im Betriebsvermögen. Storniere die Monatsbuchungen, die nicht mehr passen; bis dahin ist die Erklärung nicht fertig.",
            "More private use is booked for the year than its value by the months in the Betriebsvermögen. Cancel the monthly Buchungen that no longer apply; until then the return is not ready.",
        )),
        missing,
        extra,
    }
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

/// Months as the catalog names them: runs as "Juni bis Dezember", single months by name, joined by commas.
pub fn months_de(months: &[u32]) -> String {
    let name = |m: u32| MONATE[(m.clamp(1, 12) - 1) as usize];
    let mut runs: Vec<(u32, u32)> = vec![];
    for &m in months {
        match runs.last_mut() {
            Some((_, bis)) if *bis + 1 == m => *bis = m,
            _ => runs.push((m, m)),
        }
    }
    runs.iter()
        .map(|&(a, b)| {
            if a == b {
                name(a).to_string()
            } else {
                format!("{} bis {}", name(a), name(b))
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// One trip of a Fahrtenbuch.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Trip {
    pub date: Option<NaiveDate>,
    pub km_start: Option<i64>,
    pub km_end: Option<i64>,
    pub destination: String,
    pub purpose: String,
    pub partner: String,
}

/// Defects of a Fahrtenbuch: missing mandatory fields and gaps in the odometer (BMF vom 18.11.2009
/// Rdnr. 24). Whether the book is ordnungsgemäß is never decided here. (trip index from 1, German text).
pub fn logbook_defects(trips: &[Trip]) -> Vec<(usize, String)> {
    let mut out = vec![];
    let mut vorher: Option<i64> = None;
    for (i, t) in trips.iter().enumerate() {
        let n = i + 1;
        for (fehlt, was) in [
            (t.date.is_none(), "Datum fehlt"),
            (t.km_start.is_none() || t.km_end.is_none(), "Kilometerstand fehlt"),
            (t.destination.trim().is_empty(), "Reiseziel fehlt"),
            (t.purpose.trim().is_empty(), "Reisezweck fehlt"),
            (t.partner.trim().is_empty(), "Geschäftspartner fehlt"),
        ] {
            if fehlt {
                out.push((n, was.to_string()));
            }
        }
        if let (Some(v), Some(a)) = (vorher, t.km_start)
            && a != v
        {
            out.push((n, format!("Kilometerstand nicht lückenlos: {v} bis {a} ohne Eintrag")));
        }
        vorher = t.km_end.or(vorher);
    }
    out
}

// --- Gifts, Verpflegung, other limits ------------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Gift {
    /// Empty: not named.
    pub recipient: String,
    /// Net with Vorsteuer deduction, gross without (R 4.10 Abs. 3 EStR): see [`gift_amount`].
    pub amount: Decimal,
    /// On a Konto of its own (§ 4 Abs. 7 EStG).
    pub separately_booked: bool,
    /// Low-value give-aways booked together without names (R 4.11 Abs. 2 EStR).
    pub scatter_items: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, schemars::JsonSchema)]
pub struct GiftOutcome {
    pub deductible: bool,
    /// German reason when not deductible.
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Gifts {
    /// Zeile 63 "abziehbar" and "nicht abziehbar".
    pub deductible: Decimal,
    pub not_deductible: Decimal,
    pub per_gift: Vec<GiftOutcome>,
}

/// The amount a gift counts with: net when the Vorsteuer is deductible, gross otherwise.
pub fn gift_amount(net: Decimal, vat: Decimal, vorsteuer_deductible: bool) -> Decimal {
    if vorsteuer_deductible { net } else { net + vat }
}

/// Zeile 63: all gifts to the same recipient in the Wirtschaftsjahr; above the Freigrenze none is
/// deductible (§ 4 Abs. 5 Satz 1 Nr. 1, Abs. 7 EStG; R 4.10, R 4.11 EStR).
pub fn gifts(p: &Parameter, g: &[Gift]) -> Result<Gifts, Fehlt> {
    let grenze = p.d("geschenke", "freigrenze")?;
    let summe = |name: &str| -> Decimal {
        g.iter()
            .filter(|x| x.recipient.trim().eq_ignore_ascii_case(name.trim()))
            .map(|x| x.amount)
            .sum()
    };
    let mut out = Gifts::default();
    for x in g {
        let grund = if !x.separately_booked {
            Some("Aufwendung nach § 4 Abs. 5 Satz 1 Nr. 1 EStG auf allgemeinem Konto".to_string())
        } else if x.recipient.trim().is_empty() && !x.scatter_items {
            Some("Empfänger fehlt".to_string())
        } else if !x.recipient.trim().is_empty() && summe(&x.recipient) > grenze {
            Some(format!(
                "Geschenke an {} im Wirtschaftsjahr über der Freigrenze",
                x.recipient.trim()
            ))
        } else {
            None
        };
        if grund.is_some() {
            out.not_deductible += x.amount;
        } else {
            out.deductible += x.amount;
        }
        out.per_gift.push(GiftOutcome {
            deductible: grund.is_none(),
            reason: grund,
        });
    }
    Ok(out)
}

/// A gift with deducted Vorsteuer, for § 15 Abs. 1a UStG.
#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
pub struct GiftVat {
    pub recipient: String,
    /// The day it was given (the Voranmeldungszeitraum of a correction).
    pub given: NaiveDate,
    /// Anschaffungskosten, net when the Vorsteuer is deductible (R 9b Abs. 2 EStR).
    pub net: Decimal,
    pub vat: Decimal,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, schemars::JsonSchema)]
pub struct GiftVatOutcome {
    /// Vorsteuer of this gift deducted in its Voranmeldung (Kennzahl 66).
    pub deductible: Decimal,
    /// Reduction of the Vorsteuer deducted for earlier gifts to the same recipient in the calendar
    /// year, in the Voranmeldung of this gift (negative Kennzahl 66; § 17 Abs. 2 Nr. 5 UStG).
    pub correction: Decimal,
    /// Indices of the earlier gifts whose Vorsteuer this one reduces.
    pub corrects: Vec<usize>,
}

/// Vorsteuer of gifts (§ 15 Abs. 1a UStG; Abschnitt 15.6 Abs. 4 and 5 UStAE; kb
/// betriebsausgaben-abzugsbeschraenkungen.md, "Folgen für die Software"): per recipient and calendar
/// year in the order given; the gift that takes the sum above the Freigrenze has no deductible
/// Vorsteuer and reduces the Vorsteuer deducted for the earlier ones in its own period; earlier
/// periods stay unchanged. Outcomes in the order of `g`.
pub fn gift_vorsteuer(p: &Parameter, g: &[GiftVat]) -> Result<Vec<GiftVatOutcome>, Fehlt> {
    let grenze = p.d("geschenke", "freigrenze")?;
    let mut out = vec![GiftVatOutcome::default(); g.len()];
    let mut order: Vec<usize> = (0..g.len()).collect();
    order.sort_by_key(|&i| (g[i].given, i));
    for (i, x) in order.iter().map(|&i| (i, &g[i])) {
        let gleich = |y: &GiftVat| {
            y.recipient.trim().eq_ignore_ascii_case(x.recipient.trim()) && y.given.year() == x.given.year()
        };
        let frueher: Vec<usize> = order
            .iter()
            .copied()
            .take_while(|&j| j != i)
            .filter(|&j| gleich(&g[j]))
            .collect();
        let summe: Decimal = frueher.iter().map(|&j| g[j].net).sum::<Decimal>() + x.net;
        if summe <= grenze {
            out[i].deductible = x.vat;
            continue;
        }
        let offen: Vec<usize> = frueher.into_iter().filter(|&j| !out[j].deductible.is_zero()).collect();
        let already: Vec<usize> = out.iter().flat_map(|o| o.corrects.clone()).collect();
        let offen: Vec<usize> = offen.into_iter().filter(|j| !already.contains(j)).collect();
        out[i].correction = -offen.iter().map(|&j| g[j].vat).sum::<Decimal>();
        out[i].corrects = offen;
    }
    Ok(out)
}

/// A business trip of the Unternehmer within Germany.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
pub struct BusinessTrip {
    pub departure: NaiveDateTime,
    pub return_at: NaiveDateTime,
    pub overnight: bool,
    pub abroad: bool,
    /// First day at the same place of a longer activity there (three-month limit).
    pub activity_since: Option<NaiveDate>,
}

/// Verpflegungspauschalen per calendar day (§ 4 Abs. 5 Satz 1 Nr. 5, § 9 Abs. 4a EStG); restaurant
/// bills of the own meals are no Betriebsausgabe. A trip abroad is asked (other amounts apply).
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct PerDiemDay {
    pub date: NaiveDate,
    pub amount: Decimal,
    /// German reason when the day counts nothing for the three-month limit.
    pub reason: Option<&'static str>,
}

pub fn per_diem(p: &Parameter, t: &BusinessTrip) -> Result<Result<Vec<PerDiemDay>, Offen>, Fehlt> {
    if t.abroad {
        return Ok(Err(rueckfrage(
            "per_diem_abroad",
            "Für eine Reise ins Ausland gelten eigene Pauschalen je Land. Gib den Betrag der Verpflegungspauschalen dieser Reise an.",
            "A trip abroad has amounts of its own per country. State the Verpflegungspauschalen of this trip.",
        )));
    }
    let v = |f| p.d("verpflegung", f);
    let (ab, bis) = (t.departure.date(), t.return_at.date());
    let monate = Months::new(v("hoechstens_monate")?.try_into().unwrap_or(3));
    let grenze = t.activity_since.and_then(|s| s.checked_add_months(monate));
    let mut out = vec![];
    for tag in ab.iter_days().take_while(|d| *d <= bis) {
        let betrag = if ab == bis {
            let minuten = (t.return_at - t.departure).num_minutes();
            if !t.overnight && dec(minuten) > v("eintaegig_mehr_als_stunden")? * dec(60) {
                v("eintaegig")?
            } else {
                Z
            }
        } else if tag == ab || tag == bis {
            v("an_und_abreise")?
        } else {
            v("ganzer_tag")?
        };
        let vorbei = grenze.is_some_and(|g| tag >= g);
        out.push(PerDiemDay {
            date: tag,
            amount: if vorbei { Z } else { betrag },
            reason: vorbei.then_some("mehr als drei Monate an derselben Tätigkeitsstätte"),
        });
    }
    Ok(Ok(out))
}

/// Kinds of expense whose treatment the law fixes (kb, table "Abzugsbeschränkungen und Zeilen").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExpenseKind {
    Gewerbesteuer,
    GewerbesteuerNebenleistung,
    /// Einkommensteuer, Solidaritätszuschlag, Kirchensteuer and their Nebenleistungen.
    Personensteuer,
    UmsatzsteuerZinsen,
    UmsatzsteuerZuschlag,
    /// Geldbuße, Ordnungsgeld, Verwarnungsgeld of a German or EU authority or court.
    GeldbusseInlandEu,
    GeldbusseDrittstaat,
    Geldstrafe,
    /// Jagd, Fischerei, Segel- or Motorjacht and Bewirtung there.
    JagdJacht,
    /// Clothing: whether it is typical work clothing is the person's statement; typical work clothing
    /// is an Arbeitsmittel (§ 9 Abs. 1 Satz 3 Nr. 6 EStG; H 4.7 EStH), civil clothing private.
    Kleidung,
    /// Overnight stays and other travel costs (Zeile 45).
    Uebernachtung,
    /// Arbeitsmittel such as office supplies and specialist literature (Zeile 52).
    Arbeitsmittel,
    /// Telephone and internet, business share (Zeile 44).
    Telekommunikation,
}

/// Where an expense goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Treatment {
    /// A line of the Anlage EÜR in full.
    Line(u32),
    /// Zeile 68 "nicht abziehbar".
    NotDeductible68,
    /// No Betriebsausgabe: paid from the business account it is an Entnahme.
    Entnahme,
    /// A Betriebsausgabe whose line the person names.
    Deductible,
    Asked,
}

/// The treatment of a kind (§ 4 Abs. 5 Satz 1 Nr. 4 and 8, Abs. 5b, § 12 Nr. 1, 3, 4 EStG; Anleitung
/// zur Anlage EÜR 2026, Zeilen 44, 45, 52, 57, 61, 68). `typical_work_clothing` only for clothing.
pub fn treatment(kind: ExpenseKind, typical_work_clothing: Option<bool>) -> Treatment {
    use ExpenseKind::*;
    match kind {
        Gewerbesteuer | GewerbesteuerNebenleistung | GeldbusseInlandEu | JagdJacht => Treatment::NotDeductible68,
        Personensteuer | Geldstrafe => Treatment::Entnahme,
        UmsatzsteuerZinsen => Treatment::Line(57),
        UmsatzsteuerZuschlag => Treatment::Line(61),
        Uebernachtung => Treatment::Line(45),
        Arbeitsmittel => Treatment::Line(52),
        Telekommunikation => Treatment::Line(44),
        GeldbusseDrittstaat => Treatment::Deductible,
        Kleidung => match typical_work_clothing {
            Some(true) => Treatment::Line(52),
            Some(false) => Treatment::Entnahme,
            None => Treatment::Asked,
        },
    }
}

/// The question for clothing.
pub fn clothing_question() -> Offen {
    rueckfrage(
        "clothing_typical",
        "Kleidung ist nur abziehbar, wenn sie typische Berufskleidung ist, die nicht auch privat getragen werden kann. Gib an, ob das zutrifft; sonst ist es eine Privatentnahme.",
        "Clothing is deductible only as typical work clothing that cannot be worn privately as well. State whether that applies; otherwise it is a private withdrawal.",
    )
}

/// The question for expenses touching the Lebensführung (§ 4 Abs. 5 Satz 1 Nr. 7 EStG): never a
/// proposed amount.
pub fn unreasonable_question() -> Offen {
    rueckfrage(
        "expense_reasonableness",
        "Diese Ausgabe berührt die Lebensführung. Soweit sie nach allgemeiner Verkehrsauffassung unangemessen ist, ist sie nicht abziehbar. Gib den unangemessenen Teil an, oder 0.",
        "This expense touches the private sphere. As far as it is unreasonable by general opinion it is not deductible. State the unreasonable part, or 0.",
    )
}

/// A mixed expense with the business share the person documented (BMF vom 06.07.2010 Rn. 11, 12):
/// below 10 percent business nothing, below 10 percent private everything, otherwise the share.
pub fn mixed_expense(p: &Parameter, betrag: Decimal, betrieblich_prozent: Decimal) -> Result<Decimal, Fehlt> {
    let u = p.d("nutzung", "untergeordnet_unter")?;
    Ok(if betrieblich_prozent < u {
        Z
    } else if HUNDERT - betrieblich_prozent < u {
        betrag
    } else {
        cent(betrag * betrieblich_prozent / HUNDERT)
    })
}

/// An asset in Privatvermögen used for the business: the business share of AfA and running costs
/// (R 4.7 Abs. 1 Satz 2 EStR).
pub fn private_asset_business_share(afa: Decimal, kosten: Decimal, betrieblich_prozent: Decimal) -> Decimal {
    cent((afa + kosten) * betrieblich_prozent / HUNDERT)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FlatRateActivity {
    /// Hauptberuflich schriftstellerisch or journalistisch.
    MainWriting,
    /// Wissenschaftliche, künstlerische, schriftstellerische Nebentätigkeit, nebenamtliche Lehr- und
    /// Prüfungstätigkeit.
    SideActivity,
    Kindertagespflege,
}

/// Zeile 24: Betriebsausgabenpauschale instead of the actual expenses (Anleitung zu Zeile 24).
pub fn flat_rate_expenses(
    p: &Parameter,
    a: FlatRateActivity,
    einnahmen: Decimal,
    kind_monate: i64,
) -> Result<Decimal, Fehlt> {
    let b = |f| p.d("betriebsausgabenpauschale", f);
    Ok(match a {
        FlatRateActivity::MainWriting => {
            cent(einnahmen * b("hauptberuflich_satz")?).min(b("hauptberuflich_hoechstens")?)
        }
        FlatRateActivity::SideActivity => cent(einnahmen * b("neben_satz")?).min(b("neben_hoechstens")?),
        FlatRateActivity::Kindertagespflege => dec(kind_monate) * b("kindertagespflege_monat")?,
    })
}

/// The cap of the Tagespauschale applies once per person (BMF vom 15.08.2023 Rn. 29, 36): what an
/// employment or another Betrieb already claims is not available again; the rest above the cap is
/// shown as not deductible.
#[test]
fn the_cap_is_applied_once_per_person() {
    let mut e = vec![];
    for f in [
        "einkommensteuer-veranlagung-2026-01-01.toml",
        "einkommensteuer-veranlagung_nachtrag_1-2026-01-01.toml",
        "einkommensteuer-betriebsausgaben-2025-01-01.toml",
    ] {
        let pfad = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../regelwerk")
            .join(f);
        let t: toml::Table = std::fs::read_to_string(pfad).unwrap().parse().unwrap();
        e.extend(serde_json::to_value(&t["eintrag"]).unwrap().as_array().unwrap().clone());
    }
    let p = Parameter::aus_inhalt(2026, &serde_json::Value::Array(e));
    let h = HomeOffice {
        year: 2026,
        days: 150,
        claimed_elsewhere: Decimal::from(600),
        ..Default::default()
    };
    let r = home_office(&p, &h).unwrap();
    assert_eq!(
        (r.tagespauschale, r.tagespauschale_not_deductible, r.days_not_deductible),
        (Some(Decimal::from(660)), Decimal::from(240), 40)
    );
}

#[cfg(test)]
mod cut_tests {
    use super::*;

    fn parameter_2026() -> Parameter {
        let w = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../regelwerk/einkommensteuer-veranlagung-2026-01-01.toml");
        let t: toml::Table = std::fs::read_to_string(w).unwrap().parse().unwrap();
        Parameter::aus_inhalt(2026, &serde_json::to_value(&t["eintrag"]).unwrap())
    }

    /// Werbegeschenke (est-wk-004; § 4 Abs. 5 Satz 1 Nr. 1 EStG, through § 9 Abs. 5 EStG for an
    /// Arbeitnehmer): the gifts of the year passed are summed per recipient, the name compared
    /// without case and outer blanks; up to the Freigrenze of 50 Euro all count, above it none.
    #[test]
    fn gifts_are_summed_per_recipient_against_the_freigrenze() {
        let w = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../regelwerk/einkommensteuer-betriebsausgaben-2025-01-01.toml");
        let t: toml::Table = std::fs::read_to_string(w).unwrap().parse().unwrap();
        let p = Parameter::aus_inhalt(2025, &serde_json::to_value(&t["eintrag"]).unwrap());
        let g = |r: &str, a: i64| Gift {
            recipient: r.into(),
            amount: Decimal::from(a),
            separately_booked: true,
            scatter_items: false,
        };
        let r = gifts(
            &p,
            &[g("Kunde K", 30), g("Kunde L", 50), g(" kunde k", 25), g("Kunde M", 40)],
        )
        .unwrap();
        assert_eq!((r.deductible, r.not_deductible), (Decimal::from(90), Decimal::from(55)));
        assert_eq!(
            r.per_gift.iter().map(|x| x.deductible).collect::<Vec<_>>(),
            [false, true, false, true]
        );
    }

    /// The answer to the question of est-az-014 Nr. 2 (kb arbeitszimmer-und-tagespauschale.md, "Folgen für die
    /// Software": the person names the side on which the cap is cut; § 4 Abs. 5 Satz 1 Nr. 6c Satz 1 EStG):
    /// 110 + 110 days are 10 days above 210, cut on the side named.
    #[test]
    fn days_split_cut_on_the_side_named() {
        let p = parameter_2026();
        let x = |cut| DaysSplit {
            only_employment: 100,
            only_business: 80,
            shared: 40,
            assigned: Some((30, 10)),
            cut: Some(cut),
        };
        let r = days_split(&p, &x(CutSide::Employment)).unwrap();
        assert_eq!(
            (r.days_anlage_n, r.anlage_n, r.days_euer, r.euer),
            (100, Some(Decimal::from(600)), 110, Some(Decimal::from(660)))
        );
        assert!(r.questions.is_empty());
        let r = days_split(&p, &x(CutSide::Business)).unwrap();
        assert_eq!(
            (r.anlage_n, r.euer),
            (Some(Decimal::from(660)), Some(Decimal::from(600)))
        );
    }
}
