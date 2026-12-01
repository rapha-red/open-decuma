//! Geringwertige Wirtschaftsgüter and Sammelposten (Books 4 block 3, verdict 5a; kb
//! buchfuehrung/hardware-gwg-nutzungsdauer.md, § 6 Abs. 2 and 2a EStG): how an acquisition is
//! treated by its net cost and the choice of the year, and the yearly dissolution of the pools.
//! The limits are rule data (`grenze` `gwg`). And the question before a line that may be such an
//! acquisition is proposed as an expense (`asset_guard`).

use decuma_commands::{Ctx, Error};
use decuma_core::{Betrag, Uuid};
use rust_decimal::RoundingStrategy;
use serde_json::{Value, json};

/// The limits of the year (rule data `grenze` `gwg`), each included.
#[derive(Debug, Clone, Copy)]
pub struct Grenzen {
    pub aufwand: Betrag,
    pub gwg: Betrag,
    pub sammelposten: Betrag,
    /// The rounding of a fifth (entry `rundung_fuenftel`).
    pub rundung: Rundung,
}

/// The rounding of a fifth of a Sammelposten (a parameter, no source gives one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rundung {
    /// To the cent, half away from zero (the default).
    Kaufmaennisch,
    /// Cut to the cent.
    Abgeschnitten,
}

impl Rundung {
    pub fn aus(wert: &str) -> Option<Self> {
        match wert {
            "kaufmaennisch" => Some(Rundung::Kaufmaennisch),
            "abgeschnitten" => Some(Rundung::Abgeschnitten),
            _ => None,
        }
    }
}

/// The choice of the Wirtschaftsjahr for every asset above the expense limit up to the pool
/// limit (§ 6 Abs. 2a Satz 5 EStG: one choice for all assets of the year).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wahl {
    Sofortabzug,
    Sammelposten,
}

/// The treatment of one acquisition, with its Konten in SKR04 (asset, expense).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behandlung {
    /// Up to the expense limit: an expense of its kind.
    Aufwand,
    /// GWG: asset 0670, written off in full in the year of acquisition on 6260.
    Gwg,
    /// Into the pool of the year: 0675, dissolved by one fifth per year on 6264.
    Sammelposten,
    /// An ordinary asset with Absetzung für Abnutzung.
    Anlage,
}

impl Behandlung {
    /// (asset Konto, expense Konto) in SKR04, kb section "Konten und Buchung in SKR04 und SKR03".
    pub fn konten(self) -> Option<(&'static str, &'static str)> {
        match self {
            Behandlung::Gwg => Some(("0670", "6260")),
            Behandlung::Sammelposten => Some(("0675", "6264")),
            Behandlung::Aufwand | Behandlung::Anlage => None,
        }
    }
}

/// The treatment of an acquisition of net cost `netto` (without deductible Vorsteuer) of an
/// abnutzbares bewegliches, selbständig nutzbares asset. Between the expense limit and the pool
/// limit the choice of the year decides; without it the product asks (Err) and books only the
/// acquisition. Selbständige Nutzbarkeit and private co-use are the person's answers, asked before.
pub fn einordnen(netto: Betrag, wahl: Option<Wahl>, g: &Grenzen) -> Result<Behandlung, &'static str> {
    if netto <= g.aufwand {
        return Ok(Behandlung::Aufwand);
    }
    if netto > g.sammelposten {
        return Ok(Behandlung::Anlage);
    }
    match (wahl.ok_or("wahl_des_jahres")?, netto <= g.gwg) {
        (Wahl::Sammelposten, _) => Ok(Behandlung::Sammelposten),
        (Wahl::Sofortabzug, true) => Ok(Behandlung::Gwg),
        (Wahl::Sofortabzug, false) => Ok(Behandlung::Anlage),
    }
}

/// The dissolution of the pool of one year of formation in `jahr`: one fifth of its total in the
/// year of formation and in each of the four following years, never reduced when an asset leaves
/// (§ 6 Abs. 2a Satz 2 and 3 EStG, R 6.13 Abs. 6 EStR). A fifth is rounded to the cent by
/// `rundung` (a parameter of the rule data) and the fifth year takes the rest.
pub fn aufloesung(summe: Betrag, bildungsjahr: i32, jahr: i32, rundung: Rundung) -> Betrag {
    let s = match rundung {
        Rundung::Kaufmaennisch => RoundingStrategy::MidpointAwayFromZero,
        Rundung::Abgeschnitten => RoundingStrategy::ToZero,
    };
    let fuenftel = (summe / Betrag::from(5)).round_dp_with_strategy(2, s);
    match jahr - bildungsjahr {
        0..=3 => fuenftel,
        4 => summe - fuenftel * Betrag::from(4),
        _ => Betrag::ZERO,
    }
}

/// The book value of the pool of one year of formation at the end of `jahr`.
pub fn buchwert(summe: Betrag, bildungsjahr: i32, jahr: i32, rundung: Rundung) -> Betrag {
    if jahr < bildungsjahr {
        return Betrag::ZERO;
    }
    summe
        - (bildungsjahr..=jahr)
            .map(|j| aufloesung(summe, bildungsjahr, j, rundung))
            .sum::<Betrag>()
}

// Internal: Books 6; kb anlagenverzeichnis-und-afa.md, "Konto, Abschreibungskonto und Nutzungsdauer je Art des Anlageguts"
/// A kind of asset of the rule data `abschluss` `anlagearten`: its Konto and Konto of the
/// Abschreibung in SKR04 numbers, how it is written off, the proposed useful life.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, schemars::JsonSchema)]
pub struct Anlageart {
    pub schluessel: String,
    #[serde(rename = "name", alias = "bezeichnung")] // the rule data keeps the German key
    pub bezeichnung: String,
    pub konto: String,
    #[serde(default)]
    pub afa_konto: Option<String>,
    /// linear, gebaeude (§ 7 Abs. 4 EStG), keine (Grund und Boden, Finanzanlagen) or im_bau (none
    /// before completion).
    pub afa: String,
    /// Sofortabzug and Sammelposten apply (abnutzbare bewegliche Wirtschaftsgüter).
    pub beweglich: bool,
    #[serde(default)]
    #[serde(rename = "years", alias = "jahre")] // the rule data keeps the German key
    pub jahre: Option<u32>,
    #[serde(default)]
    #[serde(rename = "origin", alias = "herkunft")] // the rule data keeps the German key
    pub herkunft: Option<String>,
    #[serde(default)]
    pub fundstelle: Option<String>,
    #[serde(default)]
    pub voll_im_ersten_jahr_zulaessig: bool,
}

/// The kinds of the entries of `anlagearten` (the entries with a Konto).
pub fn arten(eintraege: &[serde_json::Value]) -> Vec<Anlageart> {
    eintraege
        .iter()
        .filter(|e| e.get("konto").is_some())
        .filter_map(|e| serde_json::from_value(e.clone()).ok())
        .collect()
}

/// The treatment of an acquisition of a kind: an asset that is not abnutzbar beweglich is always
/// activated; gekaufte Software is treated like one up to the GWG limit and activated above it,
/// never put into the Sammelposten (R 5.5 Abs. 1 Satz 2 and 3 EStR; § 6 Abs. 2 Satz 1, Abs. 2a
/// Satz 1 EStG).
pub fn einordnen_art(
    art: &Anlageart,
    netto: Betrag,
    wahl: Option<Wahl>,
    g: &Grenzen,
) -> Result<Behandlung, &'static str> {
    let beweglich = art.beweglich || art.schluessel == "software" && netto <= g.gwg;
    if !beweglich {
        return Ok(Behandlung::Anlage);
    }
    einordnen(netto, wahl, g)
}

/// The yearly rate of a building in percent (§ 7 Abs. 4 Satz 1 EStG) from the entries `satz.*`:
/// Nr. 1 for a building of the Betriebsvermögen not used for living whose Bauantrag was filed after
/// 31.03.1985; else by the day of completion (Nr. 2 Buchst. a to c). Err names what is missing.
pub fn gebaeude_satz(
    eintraege: &[serde_json::Value],
    wohnzwecke: bool,
    bauantrag: Option<chrono::NaiveDate>,
    fertigstellung: Option<chrono::NaiveDate>,
) -> Result<Betrag, &'static str> {
    let satz = |k: &str| -> Result<Betrag, &'static str> {
        eintraege
            .iter()
            .find(|e| e["schluessel"] == k)
            .and_then(|e| e["satz"].as_str()?.parse().ok())
            .ok_or("satz")
    };
    let d = |y, m, t| chrono::NaiveDate::from_ymd_opt(y, m, t).expect("date");
    if !wohnzwecke {
        match bauantrag {
            Some(b) if b > d(1985, 3, 31) => return satz("satz.nr_1"),
            Some(_) => {}
            None => return Err("bauantrag"),
        }
    }
    match fertigstellung.ok_or("fertigstellung")? {
        f if f > d(2022, 12, 31) => satz("satz.nr_2_a"),
        f if f > d(1924, 12, 31) => satz("satz.nr_2_b"),
        _ => satz("satz.nr_2_c"),
    }
}

/// The Kategorien that can hold an asset (kb buchfuehrung/hardware-gwg-nutzungsdauer.md, "Frage nach einem
/// Wirtschaftsgut bei laufenden Ausgaben"); a key of a service from abroad holds none.
// ponytail: a list beside supply_kind's; a mark of the rule data once the table changes.
const CAN_HOLD_ASSET: [&str; 10] = [
    "buerobedarf",
    "ohne_steuerausweis",
    "telefon_internet",
    "software_inland",
    "software_eu",
    "software_drittland",
    "fachliteratur",
    "kleidung",
    "werbung",
    "wareneinkauf_eu",
];

/// The Rückfrage whether a line above the expense limit is an asset, and its answers.
pub const ASSET_QUESTION: &str = "asset_or_consumption";
pub const ASSET: &str = "asset";
pub const CONSUMPTION: &str = "consumption";
pub const ONGOING: &str = "ongoing_service";

/// A Kategorie asked only when the Beleg names a thing supplied or made, or describes nothing readable
/// (same table; § 6 Abs. 2 Satz 1 EStG: "Anschaffungs- oder Herstellungskosten").
const ASKED_FOR_A_THING: &str = "fremdleistung_inland";

/// Words of a description that name a thing supplied or made, or a program.
// ponytail: a word list that only asks; a fact of the reading once the port gives one.
const THING: [&str; 12] = [
    "liefer",
    "herstell",
    "anfertig",
    "fertigung",
    "programm",
    "software",
    "entwickl",
    "gerät",
    "maschine",
    "möbel",
    "hardware",
    "einrichtung",
];

/// The Kategorie of shipping: an incidental cost of the delivery on the same Beleg belongs to the
/// cost of the thing (§ 255 Abs. 1 Satz 2 HGB).
const INCIDENTAL: &str = "porto";

/// What a proposed line may be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MayBeAsset {
    No,
    /// Asked; `consumption` is proposed when the itemised positions show no single price above the
    /// limit (a person confirms it: positions may still be parts of one asset).
    Ask {
        proposed: bool,
    },
}

/// A line proposed as an expense, with what its Beleg says about it.
pub struct AssetLine<'a> {
    pub category: Option<&'a str>,
    pub line: &'a crate::eingang::ZeileFelder,
    pub positions: &'a [crate::eingang::PositionFelder],
    /// The net incidental costs of the delivery in other lines.
    pub incidental: Betrag,
    /// The Beleg names a period of the right to use it; such software is no asset.
    pub limited_right: bool,
    /// What the Beleg is for, as read.
    pub description: Option<&'a str>,
    /// The rate into euro, none when not known (asked).
    pub to_euro: Option<Betrag>,
}

fn wert(x: &Option<crate::eingang::Feld<Betrag>>) -> Option<Betrag> {
    x.as_ref().map(|x| x.wert)
}

/// The net price of a line: printed, or computed; without a rate the whole price.
fn net(z: &crate::eingang::ZeileFelder) -> Option<Betrag> {
    let (gross, rate) = (wert(&z.brutto), wert(&z.steuersatz));
    wert(&z.netto)
        .or_else(|| Some(gross? - wert(&z.steuer)?))
        .or_else(|| Some(gross? * Betrag::ONE_HUNDRED / (Betrag::ONE_HUNDRED + rate?)))
        .or(gross)
}

/// Whether all positions of the line's rate are read and add up to the line: their amounts.
fn itemised(z: &crate::eingang::ZeileFelder, positions: &[crate::eingang::PositionFelder]) -> Option<Vec<Betrag>> {
    let rate = wert(&z.steuersatz);
    let of_rate: Vec<_> = positions.iter().filter(|p| wert(&p.steuersatz) == rate).collect();
    let amounts: Vec<Betrag> = of_rate
        .iter()
        .filter_map(|p| p.brutto.as_ref())
        .filter(|b| b.zustand == crate::eingang::Zustand::Gelesen && b.wert > Betrag::ZERO)
        .map(|b| b.wert)
        .collect();
    let sum = Some(amounts.iter().sum::<Betrag>());
    (!amounts.is_empty() && amounts.len() == of_rate.len() && (sum == wert(&z.brutto) || sum == net(z)))
        .then_some(amounts)
}

/// Whether a line may be an asset above the expense limit, so that the person says first what it is
/// (§ 6 Abs. 2 and 2a EStG). Compared is the net price, also without Vorsteuerabzug (R 9b Abs. 2
/// Satz 1 and 2 EStR); a price without tax counts whole.
pub fn may_be_asset(l: &AssetLine, limit: Betrag) -> MayBeAsset {
    let category = l.category.unwrap_or_default();
    let names_thing = || {
        let texts = l
            .description
            .into_iter()
            .chain(l.positions.iter().map(|p| p.text.wert.as_str()));
        let text = texts.collect::<Vec<_>>().join(" ").to_lowercase();
        !text.chars().any(char::is_alphabetic) || THING.iter().any(|w| text.contains(w))
    };
    let held = CAN_HOLD_ASSET.contains(&category) || category == ASKED_FOR_A_THING && names_thing();
    if !held || (l.limited_right && category.starts_with("software_")) {
        return MayBeAsset::No;
    }
    let (Some(to_euro), Some(net)) = (l.to_euro, net(l.line)) else {
        return MayBeAsset::Ask { proposed: false };
    };
    let cent = |b: Betrag| (b * to_euro).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
    if cent(net + l.incidental) <= limit {
        return MayBeAsset::No;
    }
    let single = itemised(l.line, l.positions).is_some_and(|amounts| {
        let sum: Betrag = amounts.iter().sum();
        amounts.iter().all(|a| cent(*a * net / sum) <= limit)
    });
    MayBeAsset::Ask {
        proposed: single && l.incidental.is_zero(),
    }
}

/// A line that costs no more than when the earlier answer was given: a position nobody read would
/// raise it.
fn no_more_than(now: &Value, then: &Value) -> bool {
    let amount = |l: &Value| -> Option<Betrag> { ["netto", "brutto"].iter().find_map(|k| l[k].as_str()?.parse().ok()) };
    matches!((amount(now), amount(then)), (Some(n), Some(t)) if n <= t)
}

/// The description of a line's Beleg without numbers and months, to compare it with an earlier one.
fn description(text: &str) -> String {
    const MONTHS: [&str; 21] = [
        "januar",
        "februar",
        "märz",
        "april",
        "mai",
        "juni",
        "juli",
        "august",
        "september",
        "oktober",
        "november",
        "dezember",
        "january",
        "february",
        "march",
        "may",
        "june",
        "july",
        "october",
        "december",
        "maerz",
    ];
    text.to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty() && !MONTHS.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Asks about the proposal of a case with such a line: the proposal waits in the question, the case
/// has none until the answer (`answer_asset`). The same lines, answered before, are not asked again:
/// an asset has no proposal, any other answer keeps it. Some: the question it opened.
pub(crate) async fn asset_guard(ctx: &mut Ctx, vorgang: Uuid) -> Result<Option<Uuid>, Error> {
    use crate::eingang;
    let (waiting, betrieb): (Option<Value>, Uuid) =
        sqlx::query_as("select vorschlag, betrieb_id from vorgang where id = $1")
            .bind(vorgang)
            .fetch_one(ctx.db())
            .await?;
    let Some(v) = waiting
        .clone()
        .and_then(|v| serde_json::from_value::<eingang::Vorschlag>(v).ok())
    else {
        return Ok(None);
    };
    let d = &v.erfassung.belegdaten;
    let (Some(beleg), Some(day)) = (v.erfassung.beleg_id, d.leistungsdatum.or(d.belegdatum)) else {
        return Ok(None);
    };
    let Some(data) = eingang::verlauf(ctx, beleg).await?.into_iter().next() else {
        return Ok(None);
    };
    let f = data.felder;
    let limit = match crate::erfassung::gwg_jahr(ctx, betrieb, day).await {
        Ok((_, g, _)) => g.aufwand,
        // No rule data for that day: the capture refuses the proposal as well.
        Err(e) if e.code == decuma_commands::Code::Validation => return Ok(None),
        Err(e) => return Err(e),
    };
    let to_euro = match (&f.waehrung, f.brutto_gesamt()) {
        (Some(w), total) if w.wert.trim().to_uppercase() != "EUR" => crate::reading::total_in_euro(ctx, &f)
            .await?
            .zip(total.filter(|t| !t.is_zero()))
            .map(|(euro, total)| euro / total),
        _ => Some(Betrag::ONE),
    };
    let incidental: Betrag = d
        .zeilen
        .iter()
        .zip(&f.zeilen)
        .filter(|(z, _)| z.kategorie.as_deref() == Some(INCIDENTAL))
        .filter_map(|(_, read)| net(read))
        .sum();
    let found: Vec<(usize, &crate::erfassung::ZeileErfassung, MayBeAsset)> = d
        .zeilen
        .iter()
        .enumerate()
        .filter(|(_, z)| z.wirtschaftsgut.is_none())
        .filter_map(|(n, z)| {
            let read = f.zeilen.get(n)?;
            let line = AssetLine {
                category: z.kategorie.as_deref(),
                line: read,
                positions: &f.positions,
                incidental,
                // A printed month is the time of a supply, no limited right.
                limited_right: read.supply_from.is_some() || f.supply_from.is_some(),
                description: f.leistung.as_ref().map(|l| l.wert.as_str()),
                to_euro,
            };
            Some((n, z, may_be_asset(&line, limit)))
        })
        .filter(|(.., m)| *m != MayBeAsset::No)
        .collect();
    let proposed = found.iter().all(|(.., m)| *m == MayBeAsset::Ask { proposed: true });
    let lines: Vec<Value> = found
        .iter()
        .map(|(n, z, _)| {
            let read = &f.zeilen[*n];
            json!({ "line": n + 1, "category": z.kategorie, "netto": read.netto.as_ref().map(|x| x.wert), "brutto": read.brutto.as_ref().map(|x| x.wert) })
        })
        .collect();
    let open: Option<Uuid> =
        sqlx::query_scalar("select id from rueckfrage where vorgang_id = $1 and art = $2 and zustand = 'offen'")
            .bind(vorgang)
            .bind(ASSET_QUESTION)
            .fetch_optional(ctx.db())
            .await?;
    if let Some(id) = open {
        sqlx::query("update rueckfrage set zustand = 'zurueckgezogen', beantwortet_am = $2 where id = $1")
            .bind(id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
    }
    if lines.is_empty() {
        return Ok(None);
    }
    let answered: Option<String> = sqlx::query_scalar(
        "select antwort from rueckfrage where vorgang_id = $1 and art = $2 and zustand = 'beantwortet'
           and bezug->'lines' = $3 order by beantwortet_am desc limit 1",
    )
    .bind(vorgang)
    .bind(ASSET_QUESTION)
    .bind(json!(lines))
    .fetch_optional(ctx.db())
    .await?;
    if answered.as_deref().is_some_and(|a| a != ASSET) {
        return Ok(None);
    }
    let issuer = crate::reading::issuer_key(&f);
    let text = f
        .leistung
        .as_ref()
        .map(|l| description(&l.wert))
        .filter(|t| !t.is_empty());
    let mut positions: Vec<String> = f.positions.iter().map(|p| description(&p.text.wert)).collect();
    positions.sort();
    let matter = json!({ "issuer_key": issuer, "description": text, "positions": positions,
        "categories": lines.iter().map(|l| &l["category"]).collect::<Vec<_>>() });
    if answered.is_none() && issuer.is_some() && text.is_some() {
        // The person's newest answer in the matter counts; a revoked one asks again.
        let earlier: Option<(Uuid, Value)> = sqlx::query_as(
            "select id, bezug from rueckfrage where art = $1 and zustand = 'beantwortet' and bezug->'matter' = $2
               and bezug->>'answered_by_person' = 'true' order by beantwortet_am desc, id limit 1",
        )
        .bind(ASSET_QUESTION)
        .bind(&matter)
        .fetch_optional(ctx.db())
        .await?
        .filter(|(_, b): &(Uuid, Value)| b["ongoing"] == true && b["revoked_at"].is_null());
        if let Some((id, then)) = earlier
            && found.iter().zip(&lines).enumerate().all(|(i, ((n, ..), line))| {
                itemised(&f.zeilen[*n], &f.positions).is_some() || no_more_than(line, &then["lines"][i])
            })
        {
            sqlx::query(
                "update rueckfrage set bezug = bezug || jsonb_build_object('used_for',
                   (coalesce(bezug->'used_for', '[]') - $2::text) || to_jsonb($2::text)) where id = $1",
            )
            .bind(id)
            .bind(beleg.to_string())
            .execute(ctx.db())
            .await?;
            ctx.warn(
                "ongoing_service_by_issuer_answer",
                "An earlier answer for this issuer applies: an ongoing service, no asset. issuer_answer.list shows it, issuer_answer.revoke ends it.",
                "Es gilt eine frühere Antwort zu diesem Aussteller: laufende Leistung, kein Wirtschaftsgut. Du kannst sie jederzeit zurücknehmen.",
            );
            return Ok(None);
        }
    }
    sqlx::query("update vorgang set vorschlag = null where id = $1")
        .bind(vorgang)
        .execute(ctx.db())
        .await?;
    if answered.is_some() {
        eingang::zustand_setzen(ctx, vorgang, "gelesen").await?;
        return Ok(None);
    }
    let at: Vec<String> = lines.iter().map(|l| l["line"].to_string()).collect();
    let (at, limit_de) = (at.join(", "), crate::DE.eur(limit));
    let id = eingang::rueckfrage_anlegen(
        ctx,
        vorgang,
        ASSET_QUESTION,
        &[ASSET, CONSUMPTION, ONGOING],
        json!({
            "frage_de": format!("Zeile {at} des Belegs liegt über {limit_de} netto. Ist etwas davon ein Gegenstand, der länger als ein Jahr im Betrieb bleibt?"),
            "frage_en": format!("Line {at} of the Beleg is above {limit} euro net. Is any of it an object that stays in the business for more than a year?"),
            "antwort_texte_de": { ASSET: "Ja, ein Wirtschaftsgut", CONSUMPTION: format!("Verbrauch oder einzelne Gegenstände bis {limit_de}"), ONGOING: "Laufende Leistung, kein Gegenstand" },
            "antwort_texte_en": { ASSET: "Yes, an asset", CONSUMPTION: format!("Consumables or single objects up to {limit} euro"), ONGOING: "An ongoing service, no object" },
            "beleg_id": beleg,
            "belegdaten_id": data.id,
            "lines": lines,
            "matter": matter,
            "issuer_name": f.aussteller.as_ref().map(|a| &a.wert),
            "proposed": proposed.then_some(CONSUMPTION),
            "waiting": waiting,
        }),
    )
    .await?;
    Ok(Some(id))
}

/// Whether the proposal of the case stands after the guard.
pub(crate) async fn asset_settled(ctx: &mut Ctx, vorgang: Uuid) -> Result<bool, Error> {
    asset_guard(ctx, vorgang).await?;
    Ok(
        sqlx::query_scalar("select vorschlag is not null from vorgang where id = $1")
            .bind(vorgang)
            .fetch_one(ctx.db())
            .await?,
    )
}

/// The answer of `asset_or_consumption`: consumption or an ongoing service gives the case its proposal (from the corrected
/// Belegdaten, when they changed meanwhile), unbooked; an asset is captured by the person.
pub(crate) async fn answer_asset(
    ctx: &mut Ctx,
    question: Uuid,
    vorgang: Uuid,
    answer: &str,
    bezug: &Value,
) -> Result<(), Error> {
    if crate::reading::by_person(ctx) {
        sqlx::query("update rueckfrage set bezug = bezug || $2 where id = $1")
            .bind(question)
            .bind(json!({ "answered_by_person": true, "ongoing": answer == ONGOING }))
            .execute(ctx.db())
            .await?;
    }
    if answer == ASSET {
        ctx.warn(
            "capture_as_asset",
            "An asset is not proposed as an expense: capture the Beleg with wirtschaftsgut on its line (buchung.record); it is then booked by its cost and the choice of the year.",
            "Ein Wirtschaftsgut wird nicht als Aufwand vorgeschlagen: Erfasse den Beleg und gib das Wirtschaftsgut bei der Zeile an; gebucht wird dann nach den Anschaffungskosten und der Wahl des Jahres.",
        );
        return Ok(());
    }
    let beleg: Uuid = bezug["beleg_id"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| crate::internal("asset question without beleg_id"))?;
    let data = crate::eingang::verlauf(ctx, beleg).await?.into_iter().next();
    match data {
        Some(d) if json!(d.id) != bezug["belegdaten_id"] => {
            crate::eingang::zustand_setzen(ctx, vorgang, "gelesen").await?;
            crate::erfassung::vorschlag_nach_korrektur(ctx, beleg, &d.felder).await
        }
        _ => {
            sqlx::query("update vorgang set vorschlag = $2 where id = $1")
                .bind(vorgang)
                .bind(&bezug["waiting"])
                .execute(ctx.db())
                .await?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod arten_tests {
    use super::*;

    fn daten() -> Vec<serde_json::Value> {
        decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut())
            .into_iter()
            .find(|v| v.1 == "anlagearten")
            .unwrap()
            .3
            .as_array()
            .unwrap()
            .clone()
    }

    /// ja-anlage-050, -051 (Software around the GWG limit) and -055 (the rates of § 7 Abs. 4 EStG).
    #[test]
    fn software_limit_and_building_rates() {
        let e = daten();
        let sw = arten(&e).into_iter().find(|a| a.schluessel == "software").unwrap();
        let g = Grenzen {
            aufwand: Betrag::from(250),
            gwg: Betrag::from(800),
            sammelposten: Betrag::from(1000),
            rundung: Rundung::Kaufmaennisch,
        };
        let w = Some(Wahl::Sammelposten);
        assert_eq!(einordnen_art(&sw, Betrag::from(900), w, &g), Ok(Behandlung::Anlage));
        assert_eq!(
            einordnen_art(&sw, Betrag::from(700), w, &g),
            Ok(Behandlung::Sammelposten)
        );
        let d = |s: &str| s.parse().ok();
        let s = |w, b, f| gebaeude_satz(&e, w, d(b), d(f)).map(|x| x.normalize().to_string());
        assert_eq!(s(true, "", "2024-05-01"), Ok("3".into()));
        assert_eq!(s(true, "", "2010-03-01"), Ok("2".into()));
        assert_eq!(s(true, "", "1910-01-01"), Ok("2.5".into()));
        assert_eq!(s(false, "1995-01-01", ""), Ok("3".into()));
        assert_eq!(s(false, "", ""), Err("bauantrag"));
    }
}
