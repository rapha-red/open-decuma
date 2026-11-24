//! Commands and queries of Lohn 1 (contract `docs/app-contract.md`, section "Lohn 1"): the
//! database is read here, every calculation is the pure engine of this crate. Every name is a
//! payroll capability (`ist_lohn`): a team member needs the right "Sieht Lohn" (D-267, Work 1).

use chrono::{Datelike, Months, NaiveDate};
use decuma_buchhaltung::journal::{self, EigenbelegEingabe, Neu, Seite, Zeile as JZeile};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::lohnsteuer::{self, Merkmale};
use crate::monat::{self, Art, Funktion, Monat, Person};
use crate::sv;
use crate::werte::Werte;

/// The payroll Commands and queries; Work 1 maps them to the right "Sieht Lohn".
pub const NAMEN: [&str; 11] = [
    "lohnsteuer.berechnen",
    "krankenkasse.anlegen",
    "arbeitnehmer.anlegen",
    "arbeitnehmer.aendern",
    "lohn.einstellungen_setzen",
    "lohnlauf.vorschau",
    "lohnlauf.abrechnen",
    "lohnlauf.korrigieren",
    "lohnlauf.lesen",
    "lohnsteuer_anmeldung.lesen",
    "lohnsteuer_anmeldung.zeitraum_vorschlag",
];

pub fn ist_lohn(name: &str) -> bool {
    NAMEN.contains(&name)
}

pub fn commands() -> Vec<decuma_commands::Entry> {
    use decuma_commands::entry;
    vec![
        entry::<Berechnen>(),
        entry::<KrankenkasseAnlegen>(),
        entry::<ArbeitnehmerAnlegen>(),
        entry::<ArbeitnehmerAendern>(),
        entry::<EinstellungenSetzen>(),
        entry::<Vorschau>(),
        entry::<Abrechnen>(),
        entry::<Korrigieren>(),
        entry::<LaufLesen>(),
        entry::<AnmeldungLesen>(),
        entry::<ZeitraumVorschlag>(),
    ]
}

fn internal(e: impl std::fmt::Display) -> Error {
    Error::new(Code::Internal, e.to_string())
}

fn monatsende(m: NaiveDate) -> NaiveDate {
    (m.with_day(1).unwrap() + Months::new(1)).pred_opt().unwrap()
}

fn monat_parse(s: &str) -> Result<NaiveDate, Error> {
    format!("{s}-01").parse().map_err(|_| {
        Error::new(Code::Validation, format!("{s} is no month (YYYY-MM)")).de(format!("{s} ist kein Monat (JJJJ-MM)."))
    })
}

/// The payroll rule data valid on a day, merged (all sets of art `lohn`).
pub async fn werte(ctx: &mut Ctx, tag: NaiveDate) -> Result<Werte, Error> {
    let saetze: Vec<Value> = sqlx::query_scalar(
        "select inhalt from regelwerk_version where art = 'lohn' and gueltig_ab <= $1
           and (gueltig_bis is null or gueltig_bis >= $1)",
    )
    .bind(tag)
    .fetch_all(ctx.db())
    .await?;
    Werte::aus(tag.year(), &saetze.iter().collect::<Vec<_>>()).map_err(internal)
}

async fn betrieb(ctx: &mut Ctx, id: Option<Uuid>) -> Result<Uuid, Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar("select id from betrieb order by angelegt_am, id")
        .fetch_all(ctx.db())
        .await?;
    match (id, ids.as_slice()) {
        (Some(i), all) if all.contains(&i) => Ok(i),
        (None, [one]) => Ok(*one),
        (_, []) => Err(
            Error::new(Code::NotAllowed, "this Mandant has no Betrieb and therefore no payroll")
                .de("Dieser Mandant hat keinen Betrieb und damit keine Lohnabrechnung."),
        ),
        _ => Err(
            Error::new(Code::Validation, "give betrieb_id of one Betrieb of this Mandant")
                .de("Gib die betrieb_id eines Betriebs dieses Mandanten an."),
        ),
    }
}

// ---------- lohnsteuer.berechnen ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BerechnenPayload {
    /// The month of the Lohnzahlungszeitraum (YYYY-MM): it chooses the Programmablaufplan.
    pub monat: String,
    pub arbeitslohn: Decimal,
    pub lohnsteuer: Merkmale,
    pub sv: sv::Merkmale,
    #[serde(default)]
    pub geburtsdatum: Option<NaiveDate>,
    /// Land of the Betriebsstätte (two letters) for the Kirchensteuer rate.
    #[serde(default)]
    pub land: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Berechnet {
    pub lohnsteuer: Decimal,
    pub solidaritaetszuschlag: Decimal,
    pub bemessungsgrundlage_kirchensteuer: Decimal,
    pub kirchensteuer: Option<Decimal>,
    /// Eingaben und Rechenweg: the PAP inputs (cent) and its intermediate values (euro).
    pub eingaben: crate::pap2026::Eingabe,
    pub rechenweg: crate::pap2026::Ausgabe,
}

pub struct Berechnen;

impl Command for Berechnen {
    const NAME: &'static str = "lohnsteuer.berechnen";
    const DESCRIPTION: &'static str = "Lohnsteuer, Solidaritätszuschlag and Kirchensteuer of one month by the Programmablaufplan of the year, from the Lohnsteuerabzugsmerkmale and the Sozialversicherung status, with the inputs and intermediate values.";
    const KIND: Kind = Kind::Query;
    type Payload = BerechnenPayload;
    type Output = Berechnet;
    async fn handle(p: BerechnenPayload, ctx: &mut Ctx) -> Result<Berechnet, Error> {
        let m = monat_parse(&p.monat)?;
        let w = werte(ctx, monatsende(m)).await?;
        lohnsteuer::pruefen(&p.lohnsteuer)?;
        let alter = lohnsteuer::altersentlastung(&w, p.geburtsdatum, m.year())?;
        let e = lohnsteuer::eingabe_monat(
            &p.lohnsteuer,
            &lohnsteuer::vorsorge(&w, &p.sv, p.arbeitslohn)?,
            p.arbeitslohn,
            alter,
        );
        let a = lohnsteuer::pap(&w, &e)?;
        let bk = lohnsteuer::euro(a.BK);
        let kirchensteuer = match (&p.lohnsteuer.konfession, &p.land) {
            (Some(_), Some(l)) => {
                kirchensteuer_warnung(ctx);
                Some(lohnsteuer::kirchensteuer(
                    &w,
                    bk,
                    lohnsteuer::kirchensteuersatz(&w, l)?,
                )?)
            }
            _ => None,
        };
        Ok(Berechnet {
            lohnsteuer: lohnsteuer::euro(a.LSTLZZ),
            solidaritaetszuschlag: lohnsteuer::euro(a.SOLZLZZ),
            bemessungsgrundlage_kirchensteuer: bk,
            kirchensteuer,
            eingaben: e,
            rechenweg: a,
        })
    }
}

fn kirchensteuer_warnung(ctx: &mut Ctx) {
    ctx.warn(
        "kirchensteuer_ohne_kappung",
        "Kirchensteuer is the rate of the Land on the Lohnsteuer; a Kappung or Mindestbetrag of the Land is not applied.",
        "Kirchensteuer ist der Satz des Landes auf die Lohnsteuer; eine Kappung oder ein Mindestbetrag des Landes wird nicht angewandt.",
    );
}

// ---------- krankenkasse.anlegen ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KrankenkasseNeu {
    /// An existing Krankenkasse gets a new state from `gueltig_ab`.
    #[serde(default)]
    pub krankenkasse_id: Option<Uuid>,
    pub gueltig_ab: NaiveDate,
    pub name: String,
    /// Its number as Einzugsstelle.
    pub betriebsnummer: String,
    /// Land of the seat of its Hauptverwaltung (two letters): it decides the Bankarbeitstage.
    pub sitz_land: String,
    pub zusatzbeitragssatz: Decimal,
    pub umlagesatz_u1: Decimal,
    pub umlagesatz_u2: Decimal,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct KrankenkasseId {
    pub krankenkasse_id: Uuid,
}

pub struct KrankenkasseAnlegen;

impl Command for KrankenkasseAnlegen {
    const NAME: &'static str = "krankenkasse.anlegen";
    const DESCRIPTION: &'static str = "Record a Krankenkasse as Einzugsstelle with its Zusatzbeitragssatz and Umlagesätze, valid from a day; a later state of the same Krankenkasse replaces it from its day. No default rate is ever used.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = None;
    type Payload = KrankenkasseNeu;
    type Output = KrankenkasseId;
    async fn handle(p: KrankenkasseNeu, ctx: &mut Ctx) -> Result<KrankenkasseId, Error> {
        let _: decuma_mandant::fristen::Land =
            serde_json::from_value(Value::String(p.sitz_land.clone())).map_err(|_| {
                Error::new(Code::Validation, "sitz_land is the two-letter code of a Land")
                    .de("sitz_land ist das Kürzel eines Landes.")
            })?;
        let id = p.krankenkasse_id.unwrap_or_else(Uuid::new_v4);
        sqlx::query(
            "insert into krankenkasse (mandant_id, id, gueltig_ab, name, betriebsnummer, sitz_land, zusatzbeitragssatz,
               umlagesatz_u1, umlagesatz_u2, angelegt_am) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(p.gueltig_ab)
        .bind(p.name.trim())
        .bind(p.betriebsnummer.trim())
        .bind(&p.sitz_land)
        .bind(p.zusatzbeitragssatz)
        .bind(p.umlagesatz_u1)
        .bind(p.umlagesatz_u2)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(KrankenkasseId { krankenkasse_id: id })
    }
}

// ---------- arbeitnehmer ----------

/// The state of an Arbeitnehmer from a day: Beschäftigung, Lohnsteuerabzugsmerkmale, Sozialversicherung.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stand {
    pub art: Art,
    pub beginn: NaiveDate,
    #[serde(default)]
    pub ende: Option<NaiveDate>,
    /// Fixed monthly Arbeitsentgelt.
    pub arbeitslohn: Decimal,
    pub lohnsteuer: Merkmale,
    /// The day the Merkmale were read in the official portal.
    pub elstam_abgerufen_am: NaiveDate,
    pub sv: sv::Merkmale,
    #[serde(default)]
    pub krankenkasse_id: Option<Uuid>,
    #[serde(default)]
    pub geburtsdatum: Option<NaiveDate>,
    /// For a Geschäftsführer: where his status comes from (eigene_angabe or bescheid); required.
    #[serde(default)]
    pub status_herkunft: Option<String>,
    #[serde(default)]
    pub wohnsitz_land: Option<String>,
    /// Minijob: exempt from the pension insurance on application.
    #[serde(default)]
    pub von_rv_befreit: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArbeitnehmerNeu {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub name: String,
    pub gueltig_ab: NaiveDate,
    pub stand: Stand,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ArbeitnehmerId {
    pub arbeitnehmer_id: Uuid,
    pub personalnummer: i32,
}

fn stand_pruefen(ctx: &mut Ctx, s: &Stand) -> Result<(), Error> {
    lohnsteuer::pruefen(&s.lohnsteuer)?;
    if s.art == Art::Geschaeftsfuehrer {
        match s.status_herkunft.as_deref() {
            Some("eigene_angabe") => ctx.warn(
                "status_eigene_angabe",
                "The status of the Geschäftsführer in the Sozialversicherung rests on your own statement; a Statusfeststellung by the Deutsche Rentenversicherung settles it (§ 7a SGB IV).",
                "Der Status des Geschäftsführers in der Sozialversicherung beruht auf deiner eigenen Angabe; verbindlich klärt ihn eine Statusfeststellung der Deutschen Rentenversicherung (§ 7a SGB IV).",
            ),
            Some("bescheid") => {}
            _ => {
                return Err(Error::new(
                    Code::Validation,
                    "status_herkunft is required for a Geschäftsführer: eigene_angabe or bescheid",
                )
                .de("Für einen Geschäftsführer ist status_herkunft nötig: eigene_angabe oder bescheid.")
                .next("Say where the status comes from; nothing is preselected.")
                .next_de("Gib an, woher der Status stammt; nichts ist vorbelegt."));
            }
        }
    }
    if s.sv.krankenversicherung == sv::Krankenversicherung::Pflicht
        && s.krankenkasse_id.is_none()
        && s.art != Art::Minijob
    {
        return Err(Error::new(
            Code::Validation,
            "krankenkasse_id is required for a gesetzlich insured person",
        )
        .de("Für eine gesetzlich versicherte Person ist krankenkasse_id nötig.")
        .next("Record the Krankenkasse first (krankenkasse.anlegen).")
        .next_de("Zuerst die Krankenkasse anlegen (krankenkasse.anlegen)"));
    }
    Ok(())
}

async fn stand_eintragen(ctx: &mut Ctx, id: Uuid, ab: NaiveDate, s: &Stand) -> Result<(), Error> {
    // A state from a day of a settled month would rewrite it.
    let gesperrt: bool = sqlx::query_scalar(
        "select exists(select 1 from lohnlauf l where l.monat >= date_trunc('month', $1::date)
           and not exists (select 1 from lohnlauf_korrektur k where k.lohnlauf_id = l.id))",
    )
    .bind(ab)
    .fetch_one(ctx.db())
    .await?;
    if gesperrt {
        return Err(Error::new(
            Code::Conflict,
            "a settled month would change; a settled Abrechnung never changes",
        )
        .de("Ein abgerechneter Monat würde sich ändern; eine abgerechnete Abrechnung ändert sich nie.")
        .next("Lauf korrigieren, or give a gueltig_ab after the last settled month.")
        .next_de("Lauf korrigieren"));
    }
    sqlx::query(
        "insert into arbeitnehmer_stand (mandant_id, arbeitnehmer_id, gueltig_ab, daten, angelegt_am) values ($1, $2, $3, $4, $5)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(ab)
    .bind(serde_json::to_value(s).map_err(internal)?)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

pub struct ArbeitnehmerAnlegen;

impl Command for ArbeitnehmerAnlegen {
    const NAME: &'static str = "arbeitnehmer.anlegen";
    const DESCRIPTION: &'static str = "Add an Arbeitnehmer of a Betrieb with his first state (Beschäftigung, Lohnsteuerabzugsmerkmale as read in the official portal, Sozialversicherung status) valid from a day.";
    type Payload = ArbeitnehmerNeu;
    type Output = ArbeitnehmerId;
    async fn handle(p: ArbeitnehmerNeu, ctx: &mut Ctx) -> Result<ArbeitnehmerId, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        stand_pruefen(ctx, &p.stand)?;
        let nr: i32 = sqlx::query_scalar("select coalesce(max(personalnummer), 0) + 1 from arbeitnehmer")
            .fetch_one(ctx.db())
            .await?;
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into arbeitnehmer (mandant_id, id, betrieb_id, personalnummer, name, angelegt_am) values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(b)
        .bind(nr)
        .bind(p.name.trim())
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        stand_eintragen(ctx, id, p.gueltig_ab, &p.stand).await?;
        Ok(ArbeitnehmerId {
            arbeitnehmer_id: id,
            personalnummer: nr,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArbeitnehmerAenderung {
    pub arbeitnehmer_id: Uuid,
    pub gueltig_ab: NaiveDate,
    pub stand: Stand,
}

pub struct ArbeitnehmerAendern;

impl Command for ArbeitnehmerAendern {
    const NAME: &'static str = "arbeitnehmer.aendern";
    const DESCRIPTION: &'static str =
        "A new state of an Arbeitnehmer valid from a day; settled months keep the state they were settled with.";
    type Payload = ArbeitnehmerAenderung;
    type Output = ArbeitnehmerId;
    async fn handle(p: ArbeitnehmerAenderung, ctx: &mut Ctx) -> Result<ArbeitnehmerId, Error> {
        let nr: Option<i32> = sqlx::query_scalar("select personalnummer from arbeitnehmer where id = $1")
            .bind(p.arbeitnehmer_id)
            .fetch_optional(ctx.db())
            .await?;
        let nr = nr.ok_or_else(|| {
            Error::new(Code::NotFound, "no such Arbeitnehmer").de("Diesen Arbeitnehmer gibt es nicht.")
        })?;
        stand_pruefen(ctx, &p.stand)?;
        stand_eintragen(ctx, p.arbeitnehmer_id, p.gueltig_ab, &p.stand).await?;
        Ok(ArbeitnehmerId {
            arbeitnehmer_id: p.arbeitnehmer_id,
            personalnummer: nr,
        })
    }
}

// ---------- lohn.einstellungen_setzen ----------

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Einstellungen {
    /// Land of the Betriebsstätte (two letters): Finanzamt, Kirchensteuer rate, Fristen.
    pub land: String,
    /// The Krankenkasse found the Betrieb in the Umlage U1 this year (asked yearly, not determined).
    pub u1_pflichtig: bool,
    /// Lohnsteuer-Anmeldungszeitraum confirmed by the person (§ 41a Abs. 2 EStG): monat,
    /// vierteljahr or jahr; the Lohnsteuer-Anmeldung is refused until it is set.
    #[serde(default)]
    pub anmeldungszeitraum: Option<Anmeldungszeitraum>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Anmeldungszeitraum {
    Monat,
    Vierteljahr,
    Jahr,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EinstellungenPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub gueltig_ab: NaiveDate,
    pub einstellungen: Einstellungen,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Ok_ {
    pub ok: bool,
}

pub struct EinstellungenSetzen;

impl Command for EinstellungenSetzen {
    const NAME: &'static str = "lohn.einstellungen_setzen";
    const DESCRIPTION: &'static str =
        "Payroll settings of a Betrieb valid from a day: Land of the Betriebsstätte, participation in the Umlage U1.";
    type Payload = EinstellungenPayload;
    type Output = Ok_;
    async fn handle(p: EinstellungenPayload, ctx: &mut Ctx) -> Result<Ok_, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        sqlx::query(
            "insert into lohn_einstellung (mandant_id, betrieb_id, gueltig_ab, daten, angelegt_am) values ($1, $2, $3, $4, $5)",
        )
        .bind(ctx.target.id())
        .bind(b)
        .bind(p.gueltig_ab)
        .bind(serde_json::to_value(&p.einstellungen).map_err(internal)?)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Ok_ { ok: true })
    }
}

// ---------- the month ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MonatPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// YYYY-MM
    pub monat: String,
}

/// What a run of a month reads: settings, persons employed in the month with their state valid
/// at its end, the Einzugsstelle of each.
struct Daten {
    betrieb: Uuid,
    monat: NaiveDate,
    einstellungen: Einstellungen,
    personen: Vec<(Uuid, String, Stand, Person)>,
    werte: Werte,
}

async fn daten(ctx: &mut Ctx, betrieb_id: Option<Uuid>, monat: &str) -> Result<Daten, Error> {
    let b = betrieb(ctx, betrieb_id).await?;
    let m = monat_parse(monat)?;
    let ende = monatsende(m);
    let werte = werte(ctx, ende).await?;
    let e: Option<Value> = sqlx::query_scalar(
        "select daten from lohn_einstellung where betrieb_id = $1 and gueltig_ab <= $2 order by gueltig_ab desc limit 1",
    )
    .bind(b)
    .bind(ende)
    .fetch_optional(ctx.db())
    .await?;
    let einstellungen: Einstellungen = serde_json::from_value(e.ok_or_else(|| {
        Error::new(
            Code::Validation,
            "the payroll settings of the Betrieb are missing for this month",
        )
        .de("Für diesen Monat fehlen die Lohneinstellungen des Betriebs.")
        .next("Set them with lohn.einstellungen_setzen (Land, Umlage U1).")
        .next_de("Lohneinstellungen setzen (Land, Umlage U1)")
    })?)
    .map_err(internal)?;
    let rows: Vec<(Uuid, i32, String, Value)> = sqlx::query_as(
        "select a.id, a.personalnummer, a.name, s.daten from arbeitnehmer a
           join lateral (select daten from arbeitnehmer_stand where arbeitnehmer_id = a.id and gueltig_ab <= $2
                         order by gueltig_ab desc limit 1) s on true
         where a.betrieb_id = $1 order by a.personalnummer",
    )
    .bind(b)
    .bind(ende)
    .fetch_all(ctx.db())
    .await?;
    let mut personen = Vec::new();
    for (id, nr, name, d) in rows {
        let s: Stand = serde_json::from_value(d).map_err(internal)?;
        if s.beginn > ende || s.ende.is_some_and(|e| e < m) {
            continue;
        }
        if s.beginn > m || s.ende.is_some_and(|e| e < ende) {
            // Entry or exit inside the month: the Lohnsteuer of the days rests on open points.
            crate::teilmonat::alle(
                &werte,
                !s.lohnsteuer.freibetrag_monat.is_zero(),
                s.lohnsteuer.konfession.is_some(),
            )
            .map_err(|e| Error {
                message: format!("{name}: {}", e.message),
                message_de: e.message_de.map(|d| format!("{name}: {d}")),
                ..e
            })?;
        }
        let mut sv_m = s.sv.clone();
        let (einzugsstelle, umlagen) = match s.krankenkasse_id {
            Some(k) => {
                let r: Option<(String, Decimal, Decimal, Decimal)> = sqlx::query_as(
                    "select betriebsnummer, zusatzbeitragssatz, umlagesatz_u1, umlagesatz_u2 from krankenkasse
                      where id = $1 and gueltig_ab <= $2 order by gueltig_ab desc limit 1",
                )
                .bind(k)
                .bind(ende)
                .fetch_optional(ctx.db())
                .await?;
                let (bnr, zb, u1, u2) = r.ok_or_else(|| {
                    Error::new(
                        Code::Validation,
                        format!("{name}: the Krankenkasse has no rates for this month"),
                    )
                    .de(format!("{name}: Für diesen Monat hat die Krankenkasse keine Sätze."))
                    .next("Record its rates (krankenkasse.anlegen with gueltig_ab).")
                    .next_de("Sätze der Krankenkasse eintragen")
                })?;
                sv_m.zusatzbeitragssatz = zb;
                (
                    Some(bnr),
                    sv::Umlagen {
                        u1_pflichtig: einstellungen.u1_pflichtig,
                        satz_u1: u1,
                        satz_u2: u2,
                    },
                )
            }
            None if s.art == Art::Minijob => (
                Some("Minijob-Zentrale".to_string()),
                sv::Umlagen {
                    u1_pflichtig: einstellungen.u1_pflichtig,
                    ..Default::default()
                },
            ),
            None => (None, sv::Umlagen::default()),
        };
        let person = Person {
            nr: nr as u32,
            art: s.art,
            arbeitslohn: s.arbeitslohn,
            lohnsteuer: s.lohnsteuer.clone(),
            sv: sv_m,
            geburtsdatum: s.geburtsdatum,
            einzugsstelle,
            umlagen,
            wohnsitz_land: s.wohnsitz_land.clone(),
            von_rv_befreit: s.von_rv_befreit,
        };
        personen.push((id, name, s, person));
    }
    Ok(Daten {
        betrieb: b,
        monat: m,
        einstellungen,
        personen,
        werte,
    })
}

fn rechnen(ctx: &mut Ctx, d: &Daten) -> Result<Monat, Error> {
    let personen: Vec<Person> = d.personen.iter().map(|p| p.3.clone()).collect();
    let m = monat::abrechnen(&d.werte, &d.einstellungen.land, &personen)?;
    if m.abrechnungen.iter().any(|a| a.konfession.is_some()) {
        kirchensteuer_warnung(ctx);
    }
    let vpg = d.werte.d("sv.versicherungspflichtgrenze_jahr")?;
    for (_, name, _, p) in d
        .personen
        .iter()
        .filter(|p| m.ueber_versicherungspflichtgrenze.contains(&p.3.nr))
    {
        let _ = p;
        ctx.warn(
            "versicherungspflichtgrenze_ueberschritten",
            &format!("{name}: the regular yearly pay lies above the Versicherungspflichtgrenze of {vpg} euro; the duty may end with the year (§ 6 Abs. 1 Nr. 1, Abs. 4 SGB V). The status is not changed."),
            &format!("{name}: Das regelmäßige Jahresarbeitsentgelt liegt über der Versicherungspflichtgrenze von {vpg} Euro; die Pflicht kann mit Ablauf des Jahres enden (§ 6 Abs. 1 Nr. 1, Abs. 4 SGB V). Der Status wird nicht geändert."),
        );
    }
    Ok(m)
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct VorschauAusgabe {
    pub monat: String,
    pub personen: Vec<(Uuid, String)>,
    pub ergebnis: Monat,
    /// Konto per Funktion as the run would post.
    pub konten: Vec<(Funktion, String)>,
}

/// The Konto of each Funktion from the payroll rule data (`konto.<Kategorie>`), checked against the
/// Kontenplan; a missing one refuses and names the Kategorie.
fn konten(w: &Werte, plan: &journal::Plan, funktionen: &[Funktion]) -> Result<Vec<(Funktion, String)>, Error> {
    let mut out = Vec::new();
    for f in funktionen {
        let konto = w
            .s(&format!("konto.{}.{}", plan.version.kennung, f.kategorie()))
            .ok()
            .filter(|k| plan.konten.contains_key(k))
            .ok_or_else(|| {
                Error::new(
                    Code::Conflict,
                    format!(
                        "The Kontenrahmen of the Betrieb has no Konto for the Kategorie {} ({}).",
                        f.kategorie(),
                        f.name()
                    ),
                )
                .de(format!(
                    "Der Kontenrahmen des Betriebs hat kein Konto für die Kategorie {} ({}).",
                    f.kategorie(),
                    f.name()
                ))
                .next("Update the Regelwerk; the run posts only to Konten of the Kontenrahmen.")
                .next_de("Regelwerk aktualisieren")
            })?;
        out.push((*f, konto));
    }
    Ok(out)
}

pub struct Vorschau;

impl Command for Vorschau {
    const NAME: &'static str = "lohnlauf.vorschau";
    const DESCRIPTION: &'static str = "The payroll month for every Arbeitnehmer employed in it, gross to net with every step, the Beitragsnachweise, the Kennzahlen of the Lohnsteuer-Anmeldung and the Buchungen it would post; refused with what stands in the way.";
    const KIND: Kind = Kind::Query;
    type Payload = MonatPayload;
    type Output = VorschauAusgabe;
    async fn handle(p: MonatPayload, ctx: &mut Ctx) -> Result<VorschauAusgabe, Error> {
        let d = daten(ctx, p.betrieb_id, &p.monat).await?;
        let ergebnis = rechnen(ctx, &d)?;
        let plan = journal::plan(ctx, d.betrieb, monatsende(d.monat), false).await?;
        let mut f: Vec<Funktion> = ergebnis.buchungen.iter().map(|z| z.funktion).collect();
        f.sort();
        f.dedup();
        Ok(VorschauAusgabe {
            monat: p.monat,
            personen: d.personen.iter().map(|p| (p.0, p.1.clone())).collect(),
            konten: konten(&d.werte, &plan, &f)?,
            ergebnis,
        })
    }
}

async fn aktiver_lauf(
    ctx: &mut Ctx,
    betrieb: Uuid,
    monat: NaiveDate,
) -> Result<Option<(Uuid, Value, Vec<Uuid>)>, Error> {
    Ok(sqlx::query_as(
        "select l.id, l.ergebnis, l.buchungen from lohnlauf l where l.betrieb_id = $1 and l.monat = $2
           and not exists (select 1 from lohnlauf_korrektur k where k.lohnlauf_id = l.id)",
    )
    .bind(betrieb)
    .bind(monat)
    .fetch_optional(ctx.db())
    .await?)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AbrechnenPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    /// YYYY-MM
    pub monat: String,
    /// The day of the Lohnzahlung, inside the month it settles; never assumed.
    pub lohnzahlung: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Abgerechnet {
    pub lohnlauf_id: Uuid,
    pub beleg_id: Uuid,
    pub buchungen: Vec<Uuid>,
    pub ergebnis: Monat,
}

pub struct Abrechnen;

impl Command for Abrechnen {
    const NAME: &'static str = "lohnlauf.abrechnen";
    const DESCRIPTION: &'static str = "Settle a month in one transaction: store every Abrechnung with its inputs and rule data, post the Buchungen on the day of the Lohnzahlung with the Lohnjournal as Eigenbeleg. One run per Betrieb and month; a mistake is answered by lohnlauf.korrigieren.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AbrechnenPayload;
    type Output = Abgerechnet;
    async fn handle(p: AbrechnenPayload, ctx: &mut Ctx) -> Result<Abgerechnet, Error> {
        let d = daten(ctx, p.betrieb_id, &p.monat).await?;
        if p.lohnzahlung < d.monat || p.lohnzahlung > monatsende(d.monat) {
            return Err(Error::new(
                Code::Validation,
                "a Lohnzahlung on a day outside the month it settles is not supported yet",
            )
            .de("Eine Lohnzahlung an einem Tag außerhalb des abgerechneten Monats wird noch nicht unterstützt.")
            .next("Give a day of the month as lohnzahlung.")
            .next_de("Einen Tag des Monats als Lohnzahlung angeben"));
        }
        if aktiver_lauf(ctx, d.betrieb, d.monat).await?.is_some() {
            return Err(Error::new(Code::Conflict, format!("{} is settled already", p.monat))
                .de(format!("{} ist schon abgerechnet.", p.monat))
                .next("Lauf korrigieren (lohnlauf.korrigieren), then settle again.")
                .next_de("Lauf korrigieren"));
        }
        if d.personen.is_empty() {
            return Err(Error::new(Code::Validation, "nobody is employed in this month")
                .de("In diesem Monat ist niemand beschäftigt."));
        }
        let ergebnis = rechnen(ctx, &d)?;
        let plan = journal::plan(ctx, d.betrieb, p.lohnzahlung, true).await?;
        let mut fs: Vec<Funktion> = ergebnis.buchungen.iter().map(|z| z.funktion).collect();
        fs.sort();
        fs.dedup();
        let konten = konten(&d.werte, &plan, &fs)?;
        let konto = |f: Funktion| konten.iter().find(|k| k.0 == f).unwrap().1.clone();
        let brutto: Decimal = ergebnis.abrechnungen.iter().map(|a| a.brutto).sum();
        let beleg = journal::eigenbeleg_anlegen(
            ctx,
            &EigenbelegEingabe {
                begruendung: "Lohnjournal des Lohnlaufs: die Abrechnung entsteht im Betrieb selbst".into(),
                empfaenger: "Arbeitnehmer, Finanzamt und Einzugsstellen".into(),
                zweck: format!("Lohnabrechnung {}", p.monat),
            },
            p.lohnzahlung,
            brutto,
            None,
        )
        .await?;
        let mut buchungen = Vec::new();
        for nr in [1u32, 2, 3] {
            let zeilen: Vec<JZeile> = ergebnis
                .buchungen
                .iter()
                .filter(|z| z.nr == nr)
                .map(|z| JZeile {
                    konto: konto(z.funktion),
                    seite: if z.soll { Seite::Soll } else { Seite::Haben },
                    betrag: z.betrag,
                    steuerschluessel: None,
                    steuerschluessel_ab: None,
                    rolle: None,
                    meldedatum: None,
                    bei_zahlung: false,
                    leistung_meldedatum: None,
                    kostenstelle_id: None,
                })
                .collect();
            if zeilen.is_empty() {
                continue;
            }
            let (id, _) = journal::buchen(
                ctx,
                &plan,
                Neu {
                    betrieb: d.betrieb,
                    datum: p.lohnzahlung,
                    text: match nr {
                        1 => format!("Löhne und Gehälter {}", p.monat),
                        2 => format!("Arbeitgeberanteile und Umlagen {}", p.monat),
                        _ => format!("Pauschsteuer geringfügig Beschäftigter {}", p.monat),
                    },
                    zeilen,
                    belege: vec![beleg],
                    vorgang: None,
                    storno_von: None,
                    korrektur_von: None,
                    erfassung: None,
                },
            )
            .await?;
            buchungen.push(id);
        }
        let id = Uuid::new_v4();
        let eingaben = json!({
            "einstellungen": d.einstellungen,
            "personen": d.personen.iter().map(|p| json!({ "arbeitnehmer_id": p.0, "name": p.1, "stand": p.2 })).collect::<Vec<_>>(),
            "regelwerk_jahr": d.werte.jahr,
            "lohnzahlung": p.lohnzahlung,
        });
        sqlx::query(
            "insert into lohnlauf (mandant_id, id, betrieb_id, monat, lohnzahlung, eingaben, ergebnis, beleg_id, buchungen, angelegt_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(d.betrieb)
        .bind(d.monat)
        .bind(p.lohnzahlung)
        .bind(eingaben)
        .bind(serde_json::to_value(&ergebnis).map_err(internal)?)
        .bind(beleg)
        .bind(&buchungen)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Abgerechnet {
            lohnlauf_id: id,
            beleg_id: beleg,
            buchungen,
            ergebnis,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Korrigiert {
    pub lohnlauf_id: Uuid,
    pub storno: Vec<Uuid>,
}

pub struct Korrigieren;

impl Command for Korrigieren {
    const NAME: &'static str = "lohnlauf.korrigieren";
    const DESCRIPTION: &'static str = "Reverse the run of a month: Storno of its Buchungen, its Abrechnungen marked as replaced; nothing is deleted, payments stay, the next run is an ordinary one.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = MonatPayload;
    type Output = Korrigiert;
    async fn handle(p: MonatPayload, ctx: &mut Ctx) -> Result<Korrigiert, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let m = monat_parse(&p.monat)?;
        if m.year() != ctx.heute().year() {
            return Err(Error::new(
                Code::Conflict,
                "a correction in another calendar year than the current one is not supported yet",
            )
            .de("Eine Korrektur in einem anderen als dem laufenden Kalenderjahr wird noch nicht unterstützt.")
            .next("Settle the correction outside the product for now.")
            .next_de("Die Korrektur vorerst außerhalb des Produkts vornehmen"));
        }
        let (id, _, buchungen) = aktiver_lauf(ctx, b, m).await?.ok_or_else(|| {
            Error::new(Code::NotFound, format!("{} has no settled run", p.monat))
                .de(format!("{} ist nicht abgerechnet.", p.monat))
        })?;
        let mut storno = Vec::new();
        for bu in buchungen {
            storno.push(journal::stornieren(ctx, bu).await?.storno_id);
        }
        sqlx::query(
            "insert into lohnlauf_korrektur (mandant_id, lohnlauf_id, storno, angelegt_am) values ($1, $2, $3, $4)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&storno)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Korrigiert {
            lohnlauf_id: id,
            storno,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Lauf {
    pub lohnlauf_id: Uuid,
    pub monat: String,
    pub lohnzahlung: NaiveDate,
    pub ersetzt: bool,
    pub beleg_id: Uuid,
    pub buchungen: Vec<Uuid>,
    pub ergebnis: Value,
}

pub struct LaufLesen;

impl Command for LaufLesen {
    const NAME: &'static str = "lohnlauf.lesen";
    const DESCRIPTION: &'static str = "The runs of a month as stored, the replaced ones included.";
    const KIND: Kind = Kind::Query;
    type Payload = MonatPayload;
    type Output = Vec<Lauf>;
    async fn handle(p: MonatPayload, ctx: &mut Ctx) -> Result<Vec<Lauf>, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let m = monat_parse(&p.monat)?;
        let rows: Vec<(Uuid, NaiveDate, bool, Uuid, Vec<Uuid>, Value)> = sqlx::query_as(
            "select l.id, l.lohnzahlung, exists(select 1 from lohnlauf_korrektur k where k.lohnlauf_id = l.id),
                    l.beleg_id, l.buchungen, l.ergebnis
               from lohnlauf l where l.betrieb_id = $1 and l.monat = $2 order by l.angelegt_am",
        )
        .bind(b)
        .bind(m)
        .fetch_all(ctx.db())
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, lz, ersetzt, beleg, buchungen, ergebnis)| Lauf {
                lohnlauf_id: id,
                monat: p.monat.clone(),
                lohnzahlung: lz,
                ersetzt,
                beleg_id: beleg,
                buchungen,
                ergebnis,
            })
            .collect())
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Kennzahl {
    pub kz: String,
    pub wert: Decimal,
    /// The Abrechnungen behind it: Personalnummer and amount.
    pub abrechnungen: Vec<(u32, Decimal)>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Anmeldung {
    pub monat: String,
    pub kennzahlen: Vec<Kennzahl>,
    pub frist: Option<NaiveDate>,
    /// Gesamtbetrag against what the run posted to the liability Konto of the Lohnsteuer.
    pub journal_stimmt: bool,
}

pub struct AnmeldungLesen;

impl Command for AnmeldungLesen {
    const NAME: &'static str = "lohnsteuer_anmeldung.lesen";
    const DESCRIPTION: &'static str = "The Kennzahlen of the Lohnsteuer-Anmeldung of a month from its settled Abrechnungen, each with the Abrechnungen behind it, the Frist, and the check of the Gesamtbetrag against the Journal.";
    const KIND: Kind = Kind::Query;
    type Payload = MonatPayload;
    type Output = Anmeldung;
    async fn handle(p: MonatPayload, ctx: &mut Ctx) -> Result<Anmeldung, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let m = monat_parse(&p.monat)?;
        let e: Option<Value> = sqlx::query_scalar(
            "select daten from lohn_einstellung where betrieb_id = $1 and gueltig_ab <= $2 order by gueltig_ab desc limit 1",
        )
        .bind(b)
        .bind(monatsende(m))
        .fetch_optional(ctx.db())
        .await?;
        let zeitraum = e
            .and_then(|e| serde_json::from_value::<Einstellungen>(e).ok())
            .and_then(|e| e.anmeldungszeitraum);
        match zeitraum {
            Some(Anmeldungszeitraum::Monat) => {}
            None => {
                return Err(Error::new(
                    Code::Validation,
                    "The Lohnsteuer-Anmeldungszeitraum of the Betrieb is not set; it decides which months one Anmeldung covers.",
                )
                .de("Der Lohnsteuer-Anmeldungszeitraum des Betriebs ist nicht gesetzt; er entscheidet, welche Monate eine Anmeldung umfasst.")
                .next("Confirm the Anmeldungszeitraum (monat, vierteljahr or jahr) with lohn.einstellungen_setzen.")
                .next_de("Anmeldungszeitraum bestätigen (Monat, Vierteljahr oder Jahr)"));
            }
            Some(_) => {
                return Err(Error::new(
                    Code::Validation,
                    "A quarterly or yearly Lohnsteuer-Anmeldung is not supported yet.",
                )
                .de("Eine vierteljährliche oder jährliche Lohnsteuer-Anmeldung wird noch nicht unterstützt.")
                .next("Prepare this Anmeldung outside the product for now.")
                .next_de("Diese Anmeldung vorerst außerhalb des Produkts erstellen"));
            }
        }
        let (_, ergebnis, buchungen) = aktiver_lauf(ctx, b, m).await?.ok_or_else(|| {
            Error::new(Code::NotFound, format!("{} has no settled run", p.monat))
                .de(format!("{} ist nicht abgerechnet.", p.monat))
                .next("Settle the month first (lohnlauf.abrechnen).")
                .next_de("Zuerst den Monat abrechnen")
        })?;
        let abr = ergebnis["abrechnungen"].as_array().cloned().unwrap_or_default();
        let feld = |a: &Value, k: &str| {
            a[k].as_str()
                .and_then(|x| x.parse::<Decimal>().ok())
                .unwrap_or_default()
        };
        let liste = |k: &str, filter: &dyn Fn(&Value) -> bool| -> Vec<(u32, Decimal)> {
            abr.iter()
                .filter(|a| filter(a))
                .map(|a| (a["nr"].as_u64().unwrap_or(0) as u32, feld(a, k)))
                .collect()
        };
        let alle = |_: &Value| true;
        let ev = |a: &Value| a["konfession"] == "ev";
        let rk = |a: &Value| a["konfession"] == "rk";
        let mut kennzahlen = Vec::new();
        let kz_werte: Vec<(String, Decimal)> =
            serde_json::from_value(ergebnis["lohnsteuer_anmeldung"].clone()).map_err(internal)?;
        for (kz, wert) in kz_werte {
            let abrechnungen = match kz.as_str() {
                "42" | "48" => liste("lohnsteuer", &alle),
                "49" => liste("solidaritaetszuschlag", &alle),
                "61" => liste("kirchensteuer", &ev),
                "62" => liste("kirchensteuer", &rk),
                _ => vec![],
            };
            kennzahlen.push(Kennzahl { kz, wert, abrechnungen });
        }
        let gesamt = kennzahlen
            .iter()
            .find(|k| k.kz == "83")
            .map(|k| k.wert)
            .unwrap_or_default();
        let w = werte(ctx, monatsende(m)).await?;
        let konto = w.s(&format!(
            "konto.skr04.{}",
            Funktion::VerbindlichkeitenLohnsteuer.kategorie()
        ))?;
        let gebucht: Option<Decimal> = sqlx::query_scalar(
            "select sum(betrag) from buchungszeile where buchung_id = any($1) and konto = $2 and seite = 'haben'",
        )
        .bind(&buchungen)
        .bind(&konto)
        .fetch_one(ctx.db())
        .await?;
        let land: Option<Value> = sqlx::query_scalar(
            "select daten->'land' from lohn_einstellung where betrieb_id = $1 and gueltig_ab <= $2 order by gueltig_ab desc limit 1",
        )
        .bind(b)
        .bind(monatsende(m))
        .fetch_optional(ctx.db())
        .await?;
        let land = land.and_then(|l| serde_json::from_value(l).ok());
        let frist = decuma_mandant::fristen::frist_mit_land(
            ctx,
            "lohnsteuer_anmeldung",
            decuma_mandant::fristen::Zeitraum {
                von: m,
                bis: monatsende(m),
            },
            land,
        )
        .await
        .ok()
        .map(|f| f.abgabe_bis);
        Ok(Anmeldung {
            monat: p.monat,
            journal_stimmt: gebucht.unwrap_or_default() == gesamt,
            kennzahlen,
            frist,
        })
    }
}

// ---------- lohnsteuer_anmeldung.zeitraum_vorschlag ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VorschlagPayload {
    /// The calendar year the Anmeldungszeitraum is for.
    pub jahr: i32,
    pub grundlage: crate::monat::Grundlage,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Vorschlag {
    pub massgebende_lohnsteuer: Decimal,
    pub vorschlag: Anmeldungszeitraum,
}

pub struct ZeitraumVorschlag;

impl Command for ZeitraumVorschlag {
    const NAME: &'static str = "lohnsteuer_anmeldung.zeitraum_vorschlag";
    const DESCRIPTION: &'static str = "The Lohnsteuer-Anmeldungszeitraum the limits of § 41a Abs. 2 EStG give for a year from the Lohnsteuer of the previous year; a proposal the person confirms with lohn.einstellungen_setzen.";
    const KIND: Kind = Kind::Query;
    type Payload = VorschlagPayload;
    type Output = Vorschlag;
    async fn handle(p: VorschlagPayload, ctx: &mut Ctx) -> Result<Vorschlag, Error> {
        let w = werte(ctx, NaiveDate::from_ymd_opt(p.jahr, 1, 1).unwrap()).await?;
        let (massgebende_lohnsteuer, vorschlag) = crate::monat::anmeldungszeitraum(&w, &p.grundlage)?;
        Ok(Vorschlag {
            massgebende_lohnsteuer,
            vorschlag,
        })
    }
}

#[cfg(test)]
mod tests {
    /// Every payroll entry needs the right "Sieht Lohn", and no other entry is taken for payroll.
    #[test]
    fn recht_lohn() {
        let namen: Vec<&str> = super::commands().iter().map(|e| e.name).collect();
        assert_eq!(namen, super::NAMEN);
        for e in super::commands() {
            assert_eq!(decuma_mandant::richtlinie::recht_fuer(&e), Some("lohn"), "{}", e.name);
        }
        for e in decuma_mandant::commands()
            .iter()
            .chain(decuma_buchhaltung::commands().iter())
        {
            assert!(!decuma_mandant::richtlinie::ist_lohn(e.name), "{}", e.name);
        }
    }
}
