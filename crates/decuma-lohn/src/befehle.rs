//! Commands and queries of Lohn 1 (contract `https://decuma.de/en/docs/developers/app-contract`, section "Lohn 1"): the
//! database is read here, every calculation is the pure engine of this crate. Every name is a
//! payroll capability (`ist_lohn`): a team member needs the right "Sieht Lohn" (Work 1).

use chrono::{Datelike, Months, NaiveDate};
use decuma_buchhaltung::journal::{self, EigenbelegEingabe, Line as JZeile, Neu, Seite};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::Uuid;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::lohnsteuer::{self, Merkmale};
use crate::monat::{self, Art, Funktion, Monat, Person};
use crate::sv;
use crate::werte::Werte;

/// The payroll Commands and queries; Work 1 maps them to the right "Sieht Lohn".
pub const NAMEN: [&str; 42] = [
    "lohnsteuer.calculate",
    "krankenkasse.create",
    "employee.create",
    "employee.update",
    "employee.set_bank_details",
    "employee.record_departure",
    "payroll.set_settings",
    "payroll_run.preview",
    "payroll_run.finalize",
    "payroll_run.correct",
    "payroll_run.get",
    "lohnsteuer_anmeldung.get",
    "lohnsteuer_anmeldung.period_proposal",
    "lohnsteuer_anmeldung.release",
    "lohnsteuer_anmeldung.input_sheet",
    "lohnsteuer_anmeldung.transmit",
    "lohnsteuer_anmeldung.mark_as_transmitted",
    "lohnsteuer_anmeldung.record_external",
    "lohnsteuer_anmeldung.list",
    "lohnsteuer_anmeldung.confirm_employee_count",
    "employee.list",
    "krankenkasse.list",
    "payroll.settings",
    "lohnkonto.get",
    "payroll.payments",
    "payroll.record_payment",
    "payroll.roll_back_payment",
    "payroll.payment_file",
    "lohnsteuerbescheinigung.get",
    "sv_meldung.list",
    "sv_meldung.record",
    "sv_meldung.roll_back",
    "payroll.confirm_kirchensteuer_rate",
    "elstam.record",
    "elstam.list",
    "payroll.calendar",
    "payroll.checklist",
    "payroll.record_checklist_step",
    "payroll.unsupported_cases",
    "entgeltbescheinigung.get",
    "payroll_document.list",
    "contribution_estimate.get",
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
        entry::<BankverbindungSetzen>(),
        entry::<AustrittErfassen>(),
        entry::<EinstellungenSetzen>(),
        entry::<Vorschau>(),
        entry::<Abrechnen>(),
        entry::<Korrigieren>(),
        entry::<LaufLesen>(),
        entry::<crate::anmeldung::Lesen>(),
        entry::<ZeitraumVorschlag>(),
        entry::<crate::anmeldung::Freigeben>(),
        entry::<crate::anmeldung::Eingabeblatt>(),
        entry::<crate::anmeldung::Uebermitteln>(),
        entry::<crate::anmeldung::Vermerken>(),
        entry::<crate::anmeldung::ExternErfassen>(),
        entry::<crate::anmeldung::ListeLesen>(),
        entry::<crate::anmeldung::ZahlBestaetigen>(),
        entry::<ArbeitnehmerListe>(),
        entry::<KrankenkasseListe>(),
        entry::<EinstellungenLesen>(),
        entry::<crate::dokumente::LohnkontoLesen>(),
        entry::<crate::zahlung::ZahlungenLesen>(),
        entry::<crate::zahlung::ZahlungVermerken>(),
        entry::<crate::zahlung::ZahlungZuruecknehmen>(),
        entry::<crate::zahlung::DateiLesen>(),
        entry::<crate::jahresende::LsbLesen>(),
        entry::<crate::jahresende::SvListe>(),
        entry::<crate::jahresende::SvVermerken>(),
        entry::<crate::jahresende::SvZuruecknehmen>(),
        entry::<KirchensteuersatzBestaetigen>(),
        entry::<crate::elstam::Record>(),
        entry::<crate::elstam::List>(),
        entry::<crate::fristen::CalendarQuery>(),
        entry::<crate::checkliste::ChecklistQuery>(),
        entry::<crate::checkliste::RecordStep>(),
        entry::<crate::nicht_unterstuetzt::UnsupportedQuery>(),
        entry::<crate::dokumente::EntgeltbescheinigungLesen>(),
        entry::<crate::dokumente::DokumenteLesen>(),
        entry::<crate::schaetzung::SchaetzungLesen>(),
    ]
}

pub(crate) use decuma_commands::internal;

pub(crate) fn monatsende(m: NaiveDate) -> NaiveDate {
    (m.with_day(1).unwrap() + Months::new(1)).pred_opt().unwrap()
}

pub(crate) fn monat_parse(s: &str) -> Result<NaiveDate, Error> {
    format!("{s}-01").parse().map_err(|_| {
        Error::new(Code::Validation, format!("{s} is no month (YYYY-MM)")).de(format!("{s} ist kein Monat (JJJJ-MM)."))
    })
}

/// The payroll rule data valid on a day, merged (all sets of art `lohn`).
pub async fn werte(ctx: &mut Ctx, tag: NaiveDate) -> Result<Werte, Error> {
    let saetze: Vec<(String, Value)> = sqlx::query_as(
        "select kennung, inhalt from regelwerk_version where art = 'lohn' and gueltig_ab <= $1
           and (gueltig_bis is null or gueltig_bis >= $1)",
    )
    .bind(tag)
    .fetch_all(ctx.db())
    .await?;
    let saetze = decuma_regelwerk::mit_nachtraegen(saetze);
    Ok(Werte::aus(tag.year(), &saetze.iter().collect::<Vec<_>>())
        .map_err(internal)?
        .am(tag))
}

pub(crate) async fn betrieb(ctx: &mut Ctx, id: Option<Uuid>) -> Result<Uuid, Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar("select id from betrieb order by haupt desc, angelegt_am, id")
        .fetch_all(ctx.db())
        .await?;
    match (id, ids.as_slice()) {
        (Some(i), all) if all.contains(&i) => Ok(i),
        // Without betrieb_id: the main Betrieb, as in the Journal (decuma_buchhaltung::betrieb).
        (None, [main, ..]) => Ok(*main),
        (_, []) => Err(
            Error::new(Code::NotAllowed, "this Mandant has no Betrieb and therefore no payroll")
                .de("Hier gibt es keinen Betrieb und damit keine Lohnabrechnung."),
        ),
        _ => Err(
            Error::new(Code::Validation, "give betrieb_id of one Betrieb of this Mandant")
                .de("Gib die betrieb_id eines deiner Betriebe an."),
        ),
    }
}

// ---------- lohnsteuer.calculate ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BerechnenPayload {
    /// The month of the Lohnzahlungszeitraum (YYYY-MM): it chooses the Programmablaufplan.
    #[serde(rename = "month")]
    pub monat: String,
    pub arbeitslohn: Decimal,
    pub lohnsteuer: Merkmale,
    pub sv: sv::Merkmale,
    #[serde(default)]
    #[serde(rename = "date_of_birth")]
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
    const NAME: &'static str = "lohnsteuer.calculate";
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
        if let Some(n) = lohnsteuer::uebergang(&w) {
            ctx.warn(&n.code, &n.text, &n.text_de);
        }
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
        "kirchensteuer_without_cap",
        "Kirchensteuer: the rate of the Land on the Lohnsteuer, without Kappung and Mindestkirchensteuer.",
        "Kirchensteuer: Satz des Bundeslands auf die Lohnsteuer, ohne Kappung und Mindestkirchensteuer.",
    );
}

// ---------- krankenkasse.create ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KrankenkasseNeu {
    /// An existing Krankenkasse gets a new state from `gueltig_ab`.
    #[serde(default)]
    pub krankenkasse_id: Option<Uuid>,
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub name: String,
    /// Its number as Einzugsstelle.
    pub betriebsnummer: String,
    /// Land of the seat of its Hauptverwaltung (two letters): it decides the Bankarbeitstage.
    pub sitz_land: String,
    pub zusatzbeitragssatz: Decimal,
    pub umlagesatz_u1: Decimal,
    pub umlagesatz_u2: Decimal,
    /// The account the Kasse publishes for contributions; the transfer file uses it, it is never
    /// estimated.
    #[serde(default)]
    pub iban: Option<String>,
    /// The Kasse collects the contributions by SEPA mandate: nothing is transferred.
    #[serde(default)]
    pub lastschriftmandat: bool,
    /// The Einzugsstelle is the Deutsche Rentenversicherung Knappschaft-Bahn-See: paid to the
    /// published account of the Minijob-Zentrale, marked FKAG beside Minijob contributions.
    #[serde(default)]
    pub knappschaft: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct KrankenkasseId {
    pub krankenkasse_id: Uuid,
}

pub struct KrankenkasseAnlegen;

impl Command for KrankenkasseAnlegen {
    const NAME: &'static str = "krankenkasse.create";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Record a Krankenkasse as Einzugsstelle with its Zusatzbeitragssatz and Umlagesätze, valid from a day; a later state of the same Krankenkasse replaces it from its day. No default rate is ever used.";
    type Payload = KrankenkasseNeu;
    type Output = KrankenkasseId;
    async fn handle(p: KrankenkasseNeu, ctx: &mut Ctx) -> Result<KrankenkasseId, Error> {
        let _: decuma_mandant::fristen::Land =
            serde_json::from_value(Value::String(p.sitz_land.clone())).map_err(|_| {
                Error::new(Code::Validation, "sitz_land is the two-letter code of a Land")
                    .de("sitz_land ist das Kürzel eines Landes.")
            })?;
        let iban = p
            .iban
            .as_deref()
            .filter(|i| !i.trim().is_empty())
            .map(|i| crate::sepa::iban(i, p.name.trim()))
            .transpose()?;
        let id = p.krankenkasse_id.unwrap_or_else(Uuid::new_v4);
        sqlx::query(
            "insert into krankenkasse (mandant_id, id, gueltig_ab, name, betriebsnummer, sitz_land, zusatzbeitragssatz,
               umlagesatz_u1, umlagesatz_u2, angelegt_am, iban, lastschriftmandat, knappschaft)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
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
        .bind(iban)
        .bind(p.lastschriftmandat)
        .bind(p.knappschaft)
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
    #[serde(rename = "kind")]
    pub art: Art,
    #[serde(rename = "start")]
    pub beginn: NaiveDate,
    #[serde(default)]
    #[serde(rename = "end")]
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
    #[serde(rename = "date_of_birth")]
    pub geburtsdatum: Option<NaiveDate>,
    /// For a Geschäftsführer: where his status comes from (eigene_angabe or bescheid); required.
    #[serde(default)]
    #[serde(rename = "status_origin")]
    pub status_herkunft: Option<String>,
    #[serde(default)]
    pub wohnsitz_land: Option<String>,
    /// Minijob: exempt from the pension insurance on application.
    #[serde(default)]
    pub von_rv_befreit: bool,
    // Bank account of the person for the transfer file of the net wages: kept in the state, set
    // only by employee.set_bank_details (administration; security review of api-fix).
    #[serde(default)]
    #[schemars(skip)]
    pub iban: Option<String>,
    /// Personengruppenschlüssel of the reports to the Sozialversicherung, confirmed by the person;
    /// without it the reports propose 101 for confirmation (Minijob: from the run).
    #[serde(default)]
    pub personengruppe: Option<String>,
    /// Geschäftsführer: holds shares of the GmbH (Gesellschafter-Geschäftsführer); a change of his
    /// pay is flagged as a judgment topic unless this is false.
    #[serde(default)]
    pub gesellschafter: Option<bool>,
    /// Minijob: the day the application for the exemption from the pension insurance reached the
    /// employer; the report of the exemption follows from it.
    #[serde(default)]
    pub rv_exemption_received_on: Option<NaiveDate>,
    /// A Geschäftsführer without SV duty: insured in the Unfallversicherung as a Beschäftigter
    /// (the insurer's finding); false: not, or only as Unternehmer or voluntarily. None: not asked.
    #[serde(default)]
    #[serde(rename = "uv_insured")]
    pub uv_versichert: Option<bool>,
    /// Postal address of the person (§ 1 Abs. 1 Nr. 2 EBV, § 4 Abs. 1 Nr. 1 LStDV).
    #[serde(default)]
    pub postal_address: Option<String>,
    /// Versicherungsnummer of the Rentenversicherung (§ 1 Abs. 1 Nr. 3 EBV).
    #[serde(default)]
    pub versicherungsnummer: Option<String>,
    /// Steuerliche Identifikationsnummer (§ 1 Abs. 1 Nr. 7 EBV).
    #[serde(default)]
    pub identifikationsnummer: Option<String>,
    // Internal: kb lohn/geschaeftsfuehrer-gmbh.md, "Anwendung"
    /// For a Geschäftsführer whose status comes from a Bescheid: its date and result, the Bescheid
    /// as Beleg.
    #[serde(default)]
    pub statusfeststellung: Option<Statusfeststellung>,
}

/// The Bescheid of the Statusfeststellung (§ 7a SGB IV) of a Geschäftsführer.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Statusfeststellung {
    /// The date of the Bescheid.
    pub date: NaiveDate,
    /// Its result: the person is a Beschäftigter (§ 7 Abs. 1 SGB IV).
    pub beschaeftigter: bool,
    /// The Bescheid as Beleg (`beleg.deliver`).
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArbeitnehmerNeu {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub name: String,
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub stand: Stand,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ArbeitnehmerId {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    pub personalnummer: i32,
}

impl Stand {
    /// A Minijob exempt from the pension insurance: from the first day of the month the application
    /// reached the employer, at the earliest the start (§ 6 Abs. 4 SGB VI; kb minijob-und-midijob.md).
    pub fn rv_befreit_ab(&self) -> Option<NaiveDate> {
        self.von_rv_befreit.then(|| {
            self.rv_exemption_received_on
                .map_or(self.beginn, |r| r.with_day(1).unwrap().max(self.beginn))
        })
    }
}

fn stand_pruefen(ctx: &mut Ctx, s: &Stand) -> Result<(), Error> {
    lohnsteuer::pruefen(&s.lohnsteuer)?;
    if let Some(i) = &s.iban {
        crate::sepa::iban(i, "IBAN")?;
    }
    if s.art == Art::Geschaeftsfuehrer {
        match s.status_herkunft.as_deref() {
            Some("eigene_angabe") => ctx.warn(
                "status_own_input",
                "The status of the Geschäftsführer in the Sozialversicherung rests on your own statement; a Statusfeststellung by the Deutsche Rentenversicherung settles it (§ 7a SGB IV).",
                "Der Status des Geschäftsführers in der Sozialversicherung beruht auf deiner eigenen Angabe; verbindlich klärt ihn eine Statusfeststellung der Deutschen Rentenversicherung (§ 7a SGB IV).",
            ),
            Some("bescheid") => match &s.statusfeststellung {
                Some(b) if Some(b.beschaeftigter) == s.sv.beschaeftigter => {}
                Some(_) => {
                    return Err(Error::new(
                        Code::Validation,
                        "the status differs from the result of the Bescheid of the Statusfeststellung",
                    )
                    .de("Der Status weicht vom Ergebnis des Bescheids der Statusfeststellung ab.")
                    .next("Take the status from the Bescheid.")
                    .next_de("Status aus dem Bescheid übernehmen"));
                }
                None => {
                    return Err(Error::new(
                        Code::Validation,
                        "a status from a Bescheid needs the date and result of the Bescheid (statusfeststellung)",
                    )
                    .de("Ein Status aus einem Bescheid braucht Datum und Ergebnis des Bescheids.")
                    .next("Enter the date and result of the Bescheid, and file the Bescheid as Beleg.")
                    .next_de("Datum und Ergebnis des Bescheids eintragen und den Bescheid als Beleg ablegen"));
                }
            },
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
        .next("Record the Krankenkasse first (krankenkasse.create).")
        .next_de("Zuerst die Krankenkasse anlegen"));
    }
    Ok(())
}

pub(crate) async fn stand_eintragen(ctx: &mut Ctx, id: Uuid, ab: NaiveDate, s: &Stand) -> Result<(), Error> {
    if let Some(beleg) = s.statusfeststellung.as_ref().and_then(|b| b.beleg_id) {
        let da: bool = sqlx::query_scalar("select exists(select 1 from beleg where id = $1)")
            .bind(beleg)
            .fetch_one(ctx.db())
            .await?;
        if !da {
            return Err(Error::new(Code::NotFound, "no such Beleg for the Bescheid")
                .de("Diesen Beleg für den Bescheid gibt es nicht."));
        }
    }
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

/// Every state of an Arbeitnehmer by its day (the newest row of a day holds).
pub(crate) async fn staende(ctx: &mut Ctx, id: Uuid) -> Result<Vec<(NaiveDate, Stand)>, Error> {
    let rows: Vec<(NaiveDate, Value)> = sqlx::query_as(
        "select distinct on (gueltig_ab) gueltig_ab, daten from arbeitnehmer_stand where arbeitnehmer_id = $1
          order by gueltig_ab, nr desc",
    )
    .bind(id)
    .fetch_all(ctx.db())
    .await?;
    rows.into_iter()
        .map(|(ab, d)| Ok((ab, serde_json::from_value(d).map_err(internal)?)))
        .collect()
}

/// The monthly pay of each state as a Minijob (zero in a state of another kind).
pub(crate) fn minijob_entgelte(staende: &[(NaiveDate, Stand)]) -> Vec<(NaiveDate, Decimal)> {
    staende
        .iter()
        .map(|(ab, s)| {
            (
                *ab,
                if s.art == Art::Minijob {
                    s.arbeitslohn
                } else {
                    Decimal::ZERO
                },
            )
        })
        .collect()
}

/// kb lohn/geschaeftsfuehrer-gmbh.md, "Verdeckte Gewinnausschüttung": the pay of a
/// Gesellschafter-Geschäftsführer is flagged when it is set or changes, never assessed.
fn gehalt_warnung(ctx: &mut Ctx, s: &Stand, vorher: Option<&Stand>) {
    if s.art != Art::Geschaeftsfuehrer
        || s.gesellschafter == Some(false)
        || vorher.is_some_and(|v| v.art == Art::Geschaeftsfuehrer && v.arbeitslohn == s.arbeitslohn)
    {
        return;
    }
    ctx.warn(
        "gesellschafter_geschaeftsfuehrer_salary",
        "The amount of the salary of a Gesellschafter-Geschäftsführer and a clear agreement made in advance are a judgment topic; a part found inadequate counts as verdeckte Gewinnausschüttung and does not reduce the income (§ 8 Abs. 3 Satz 2 KStG). Decuma does not assess the salary.",
        "Die Höhe des Gehalts eines Gesellschafter-Geschäftsführers und eine klare, im Voraus getroffene Vereinbarung sind eine Frage der Beurteilung; ein unangemessener Teil gilt als verdeckte Gewinnausschüttung und mindert das Einkommen nicht (§ 8 Abs. 3 Satz 2 KStG). Decuma beurteilt das Gehalt nicht.",
    );
}

/// A Minijob is created only when its regular pay stays within the Geringfügigkeitsgrenze (the
/// yearly forecast of a fixed monthly pay: twelve times the pay against twelve times the limit;
/// kb lohn/minijob-und-midijob.md, "Folgen für die Software"); the refusal names the kind that fits.
async fn minijob_prognose(ctx: &mut Ctx, ab: NaiveDate, arbeitslohn: Decimal) -> Result<(), Error> {
    let w = werte(ctx, monatsende(ab)).await?;
    let grenze = w.d("minijob.geringfuegigkeitsgrenze")?;
    // A fixed monthly pay: the forecast of the year is twelve times the month.
    if arbeitslohn <= grenze {
        return Ok(());
    }
    let (art, art_de) = if arbeitslohn <= w.d("midijob.obergrenze")? {
        (
            "Angestellte with a pay in the Übergangsbereich (Midijob)",
            "Angestellte mit Entgelt im Übergangsbereich (Midijob)",
        )
    } else {
        ("Angestellte", "Angestellte")
    };
    Err(Error::new(
        Code::Validation,
        format!("The yearly pay of {} euro lies above twelve times the Geringfügigkeitsgrenze of {grenze} euro: this is no Minijob; the kind that fits is {art}.", arbeitslohn * Decimal::from(12)),
    )
    .de(format!(
        "Das Jahresentgelt von {} Euro liegt über dem Zwölffachen der Geringfügigkeitsgrenze von {grenze} Euro: Das ist kein Minijob; passend ist die Art {art_de}.",
        arbeitslohn * Decimal::from(12)
    ))
    .next(format!("Create the person with the kind {art}."))
    .next_de(format!("Person mit der Art {art_de} anlegen")))
}

/// § 8 Abs. 1b SGB IV (kb lohn/minijob-und-midijob.md, "Geringfügigkeitsgrenze"): exceeding the
/// limit unforeseeably is harmless in at most two calendar months of the Zeitjahr, each by at most
/// the limit itself.
fn minijob_warnung(ctx: &mut Ctx, monate: u32, grenze: Decimal) {
    ctx.warn(
        "minijob_limit_exceeded",
        &format!("The pay of the Minijob lies above the Geringfügigkeitsgrenze of {grenze} euro in {monate} months of the Zeitjahr, or above twice the limit in one month. An unforeseeable excess is harmless in at most two months, each by at most the limit (§ 8 Abs. 1b SGB IV). Check the kind of the Beschäftigung: the run of this person waits for it."),
        &format!("Das Entgelt des Minijobs liegt im Zeitjahr in {monate} Monaten über der Geringfügigkeitsgrenze von {grenze} Euro oder in einem Monat über dem Doppelten der Grenze. Ein unvorhersehbares Überschreiten ist nur in höchstens zwei Monaten und um höchstens die Grenze unschädlich (§ 8 Abs. 1b SGB IV). Prüfe die Art der Beschäftigung: Der Lohnlauf dieser Person wartet darauf."),
    );
}

pub struct ArbeitnehmerAnlegen;

impl Command for ArbeitnehmerAnlegen {
    const NAME: &'static str = "employee.create";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Add an Arbeitnehmer of a Betrieb with his first state (Beschäftigung, Lohnsteuerabzugsmerkmale as read in the official portal, Sozialversicherung status) valid from a day.";
    type Payload = ArbeitnehmerNeu;
    type Output = ArbeitnehmerId;
    async fn handle(p: ArbeitnehmerNeu, ctx: &mut Ctx) -> Result<ArbeitnehmerId, Error> {
        bankverbindung_eigen(&p.stand)?;
        let b = betrieb(ctx, p.betrieb_id).await?;
        stand_pruefen(ctx, &p.stand)?;
        if p.stand.art == Art::Minijob {
            minijob_prognose(ctx, p.gueltig_ab, p.stand.arbeitslohn).await?;
        }
        gehalt_warnung(ctx, &p.stand, None);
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
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub stand: Stand,
}

pub struct ArbeitnehmerAendern;

impl Command for ArbeitnehmerAendern {
    const NAME: &'static str = "employee.update";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str =
        "A new state of an Arbeitnehmer valid from a day; settled months keep the state they were settled with.";
    type Payload = ArbeitnehmerAenderung;
    type Output = ArbeitnehmerId;
    async fn handle(mut p: ArbeitnehmerAenderung, ctx: &mut Ctx) -> Result<ArbeitnehmerId, Error> {
        bankverbindung_eigen(&p.stand)?;
        let nr: Option<i32> = sqlx::query_scalar("select personalnummer from arbeitnehmer where id = $1")
            .bind(p.arbeitnehmer_id)
            .fetch_optional(ctx.db())
            .await?;
        let nr = nr.ok_or_else(|| {
            Error::new(Code::NotFound, "no such Arbeitnehmer").de("Diesen Arbeitnehmer gibt es nicht.")
        })?;
        stand_pruefen(ctx, &p.stand)?;
        let staende = staende(ctx, p.arbeitnehmer_id).await?;
        let vorher = staende.iter().rev().find(|(ab, _)| *ab <= p.gueltig_ab).map(|x| &x.1);
        // The bank account stays as employee.set_bank_details set it.
        p.stand.iban = vorher.and_then(|v| v.iban.clone());
        gehalt_warnung(ctx, &p.stand, vorher);
        stand_eintragen(ctx, p.arbeitnehmer_id, p.gueltig_ab, &p.stand).await?;
        if p.stand.art == Art::Minijob {
            let w = werte(ctx, monatsende(p.gueltig_ab)).await?;
            let grenze = w.d("minijob.geringfuegigkeitsgrenze")?;
            let mut alle: Vec<(NaiveDate, Stand)> = staende.into_iter().filter(|(ab, _)| *ab != p.gueltig_ab).collect();
            alle.push((p.gueltig_ab, p.stand.clone()));
            alle.sort_by_key(|x| x.0);
            let monat = p.gueltig_ab.with_day(1).unwrap();
            let (n, zu_hoch) = crate::minijob::ueberschreitungen(&minijob_entgelte(&alle), monat, grenze);
            if n > 2 || zu_hoch {
                minijob_warnung(ctx, n, grenze);
            }
        }
        Ok(ArbeitnehmerId {
            arbeitnehmer_id: p.arbeitnehmer_id,
            personalnummer: nr,
        })
    }
}

/// The bank account of an Arbeitnehmer is administration (a payee of the transfer file): never in
/// the state of employee.create or employee.update.
fn bankverbindung_eigen(s: &Stand) -> Result<(), Error> {
    if s.iban.is_none() {
        return Ok(());
    }
    Err(Error::new(
        Code::Validation,
        "the bank account of an Arbeitnehmer is set by its own Command",
    )
    .de("Die Bankverbindung eines Arbeitnehmers setzt ein eigener Befehl.")
    .next("Leave iban out and set it with employee.set_bank_details (Freigabeklasse administration).")
    .next_de("Lass die IBAN weg und trag die Bankverbindung beim Arbeitnehmer eigens ein."))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bankverbindung {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    /// The person's account for the transfer file of the net wages; null removes it.
    pub iban: Option<String>,
}

/// The payee account of the net wages (security review of api-fix): administration, apart from
/// the state a bookkeeping key may change. The next transfer file uses it.
pub struct BankverbindungSetzen;

impl Command for BankverbindungSetzen {
    const NAME: &'static str = "employee.set_bank_details";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Set the bank account of an Arbeitnehmer for the transfer file of the net wages; the next transfer file uses it.";
    type Payload = Bankverbindung;
    type Output = ArbeitnehmerId;
    async fn handle(p: Bankverbindung, ctx: &mut Ctx) -> Result<ArbeitnehmerId, Error> {
        let iban = p.iban.as_deref().map(|i| crate::sepa::iban(i, "IBAN")).transpose()?;
        let nr: Option<i32> = sqlx::query_scalar("select personalnummer from arbeitnehmer where id = $1")
            .bind(p.arbeitnehmer_id)
            .fetch_optional(ctx.db())
            .await?;
        let nr = nr.ok_or_else(|| {
            Error::new(Code::NotFound, "no such Arbeitnehmer").de("Diesen Arbeitnehmer gibt es nicht.")
        })?;
        sqlx::query(
            "insert into arbeitnehmer_bankverbindung (mandant_id, id, arbeitnehmer_id, iban, actor, angelegt_am)
             values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(p.arbeitnehmer_id)
        .bind(iban)
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(ArbeitnehmerId {
            arbeitnehmer_id: p.arbeitnehmer_id,
            personalnummer: nr,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Austritt {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    /// The last day of the employment.
    #[serde(rename = "end")]
    pub ende: NaiveDate,
}

/// The stop action of the Lohnabrechnung: the employment ends; nothing else of the state changes.
pub struct AustrittErfassen;

impl Command for AustrittErfassen {
    const NAME: &'static str = "employee.record_departure";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Record the Austritt of an Arbeitnehmer (the last day of the employment); later months no longer settle him. Settled months keep their state.";
    type Payload = Austritt;
    type Output = ArbeitnehmerId;
    async fn handle(p: Austritt, ctx: &mut Ctx) -> Result<ArbeitnehmerId, Error> {
        let row: Option<(i32, NaiveDate, Value)> = sqlx::query_as(
            "select a.personalnummer, s.gueltig_ab, s.daten from arbeitnehmer a
               join lateral (select gueltig_ab, daten from arbeitnehmer_stand where arbeitnehmer_id = a.id
                             order by gueltig_ab desc, nr desc limit 1) s on true
             where a.id = $1",
        )
        .bind(p.arbeitnehmer_id)
        .fetch_optional(ctx.db())
        .await?;
        let (nr, ab, daten) = row.ok_or_else(|| {
            Error::new(Code::NotFound, "no such Arbeitnehmer").de("Diesen Arbeitnehmer gibt es nicht.")
        })?;
        let mut stand: Stand = serde_json::from_value(daten).map_err(internal)?;
        if p.ende < stand.beginn || ab > p.ende {
            return Err(Error::new(
                Code::Conflict,
                "the Austritt lies before the beginning or before the latest state of the Arbeitnehmer",
            )
            .de("Der Austritt liegt vor dem Beginn oder vor dem letzten Stand des Arbeitnehmers.")
            .next("Give the last day of the employment, on or after the latest state.")
            .next_de("letzten Tag der Beschäftigung angeben, frühestens am Tag des letzten Stands"));
        }
        // A stop action never extends: moving a recorded end later is employee.update.
        if stand.ende.is_some_and(|e| p.ende > e) {
            return Err(Error::new(
                Code::Conflict,
                "the Austritt lies after the recorded end of the employment",
            )
            .de("Der Austritt liegt nach dem schon erfassten Ende der Beschäftigung.")
            .next("To move the end later, change the Arbeitnehmer (employee.update).")
            .next_de("Arbeitnehmer ändern, um das Ende später zu legen"));
        }
        stand.ende = Some(p.ende);
        // Payroll reads the state of the month end: valid from the month of the Austritt.
        let monat = p.ende.with_day(1).unwrap_or(p.ende);
        let gueltig_ab = if ab >= monat {
            ab.succ_opt().unwrap_or(ab)
        } else {
            monat
        };
        stand_eintragen(ctx, p.arbeitnehmer_id, gueltig_ab, &stand).await?;
        Ok(ArbeitnehmerId {
            arbeitnehmer_id: p.arbeitnehmer_id,
            personalnummer: nr,
        })
    }
}

// ---------- payroll.set_settings ----------

#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnEinstellungenAngaben")]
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
    /// Finanzamt and Steuernummer of the lohnsteuerliche Betriebsstätte (one per Betrieb); the
    /// Lohnsteuer-Anmeldung uses them, the Mandant's Steuernummer when none is set.
    #[serde(default)]
    pub lohnsteuer_finanzamt: Option<String>,
    #[serde(default)]
    pub lohnsteuer_steuernummer: Option<String>,
    /// IBAN of the Finanzamt for the transfer file of the Lohnsteuer.
    #[serde(default)]
    pub finanzamt_iban: Option<String>,
    /// The eight-digit Betriebsnummer of the Betrieb: the purpose of the transfers to the
    /// Einzugsstellen and the reports to the Sozialversicherung name it.
    #[serde(default)]
    pub betriebsnummer: Option<String>,
    /// The Minijob-Zentrale collects the contributions by SEPA mandate: nothing is transferred.
    #[serde(default)]
    pub minijob_lastschriftmandat: bool,
    /// The Betrieb employs persons in a branch named in § 28a Abs. 4 SGB IV (Sofortmeldung at the
    /// start of each employment); asked, never derived. None: not answered yet.
    #[serde(default)]
    pub sofortmeldung_branch: Option<bool>,
    /// The Unternehmensnummer the Unfallversicherungsträger gave the company (UNR.S).
    #[serde(default)]
    pub uv_unternehmensnummer: Option<String>,
    /// The Höchstjahresarbeitsverdienst of the Unfallversicherungsträger (its Satzung): the
    /// Arbeitsentgelt of the UV-Jahresmeldung is capped at it; None: entered in the portal.
    #[serde(default)]
    pub uv_hoechstjahresarbeitsverdienst: Option<Decimal>,
    /// How the contributions are due before the month is settled (§ 23 Abs. 1 SGB IV): in the
    /// expected amount, or in the amount of the previous month; the difference to the run is the
    /// Restbeitrag of the next month. None: the run settles before the due day, nothing is estimated.
    #[serde(default)]
    pub contribution_estimate: Option<crate::schaetzung::Verfahren>,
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
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    #[serde(rename = "settings")]
    pub einstellungen: Einstellungen,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnOk")]
pub struct Ok_ {
    pub ok: bool,
}

pub struct EinstellungenSetzen;

impl Command for EinstellungenSetzen {
    const NAME: &'static str = "payroll.set_settings";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Payroll settings of a Betrieb valid from a day: Land of the Betriebsstätte, participation in the Umlage U1, Anmeldungszeitraum, Betriebsstätte for the Lohnsteuer, Betriebsnummer, Sofortmeldung branch, Unternehmensnummer of the Unfallversicherung, procedure of the Beitragsschätzung.";
    type Payload = EinstellungenPayload;
    type Output = Ok_;
    async fn handle(p: EinstellungenPayload, ctx: &mut Ctx) -> Result<Ok_, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        if let Some(i) = &p.einstellungen.finanzamt_iban {
            crate::sepa::iban(i, "Finanzamt")?;
        }
        if let Some(n) = &p.einstellungen.betriebsnummer
            && !(n.len() == 8 && n.bytes().all(|c| c.is_ascii_digit()))
        {
            return Err(Error::new(Code::Validation, "the Betriebsnummer has eight digits")
                .de("Die Betriebsnummer hat acht Ziffern."));
        }
        if p.einstellungen
            .uv_unternehmensnummer
            .as_deref()
            .is_some_and(|n| n.trim().is_empty())
        {
            return Err(Error::new(
                Code::Validation,
                "the Unternehmensnummer of the Unfallversicherung is empty",
            )
            .de("Die Unternehmensnummer der Unfallversicherung ist leer."));
        }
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

// ---------- payroll.confirm_kirchensteuer_rate ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KirchensteuersatzPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "year")]
    pub jahr: i32,
    /// Percent of the Lohnsteuer: the proposed rate, or the rate of your payroll.
    pub satz: Decimal,
}

pub struct KirchensteuersatzBestaetigen;

impl Command for KirchensteuersatzBestaetigen {
    const NAME: &'static str = "payroll.confirm_kirchensteuer_rate";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Confirm the Kirchensteuer rate of a year for the Land of the Betriebsstätte while the rule data only propose it (the rate of the year before, before the Kirchensteuerbeschlüsse are published), or enter another rate; the months of that year compute the Kirchensteuer with it.";
    type Payload = KirchensteuersatzPayload;
    type Output = Ok_;
    async fn handle(p: KirchensteuersatzPayload, ctx: &mut Ctx) -> Result<Ok_, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let tag = NaiveDate::from_ymd_opt(p.jahr, 12, 31)
            .ok_or_else(|| Error::new(Code::Validation, "no such year").de("Dieses Jahr gibt es nicht."))?;
        let land = crate::zahlung::einstellungen(ctx, b, tag)
            .await?
            .map(|e| e.land)
            .ok_or_else(|| {
                Error::new(
                    Code::Validation,
                    "the payroll settings of the Betrieb are missing for this year",
                )
                .de("Für dieses Jahr fehlen die Lohneinstellungen des Betriebs.")
                .next_de("Lohneinstellungen setzen (Land, Umlage U1)")
            })?;
        let w = werte(ctx, tag).await?;
        let vorschlag = w.vorschlag(&format!("kirchensteuer.satz.{land}")).ok_or_else(|| {
            Error::new(
                Code::Validation,
                format!(
                    "the Kirchensteuer rate of {} in {land} is in the rule data; there is nothing to confirm",
                    p.jahr
                ),
            )
            .de(format!(
                "Der Kirchensteuersatz {} für {land} steht im Regelwerk; es gibt nichts zu bestätigen.",
                p.jahr
            ))
        })?;
        if p.satz <= Decimal::ZERO || p.satz > Decimal::ONE_HUNDRED || p.satz.round_dp(2) != p.satz {
            return Err(Error::new(
                Code::Validation,
                format!("{} is no Kirchensteuer rate in percent", p.satz),
            )
            .de(format!("{} ist kein Kirchensteuersatz in Prozent.", p.satz)));
        }
        sqlx::query(
            "insert into lohn_kirchensteuersatz (mandant_id, id, betrieb_id, jahr, land, satz, vorschlag, actor, angelegt_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(b)
        .bind(p.jahr)
        .bind(&land)
        .bind(p.satz)
        .bind(vorschlag)
        .bind(serde_json::to_value(&ctx.actor).map_err(internal)?)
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
    #[serde(rename = "month")]
    pub monat: String,
}

/// What a run of a month reads: settings, persons employed in the month with their state valid
/// at its end, the Einzugsstelle of each.
async fn elstam_warnen(ctx: &mut Ctx, d: &Daten, tag: NaiveDate) -> Result<(), Error> {
    let p: Vec<(Uuid, String, Stand)> = d.personen.iter().map(|p| (p.0, p.1.clone(), p.2.clone())).collect();
    crate::elstam::warnen(ctx, &p, tag).await
}

struct Daten {
    betrieb: Uuid,
    monat: NaiveDate,
    einstellungen: Einstellungen,
    personen: Vec<(Uuid, String, Stand, Person)>,
    werte: Werte,
}

async fn daten(ctx: &mut Ctx, betrieb_id: Option<Uuid>, monat: &str) -> Result<Daten, Error> {
    daten_am(ctx, betrieb_id, monat, None).await
}

/// The month as `daten`, with the states of the persons valid on `stichtag` instead of the month
/// end (the expected contributions of the Beitragsschätzung).
async fn daten_am(
    ctx: &mut Ctx,
    betrieb_id: Option<Uuid>,
    monat: &str,
    stichtag: Option<NaiveDate>,
) -> Result<Daten, Error> {
    let b = betrieb(ctx, betrieb_id).await?;
    let m = monat_parse(monat)?;
    let ende = monatsende(m);
    let mut werte = werte(ctx, ende).await?;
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
        .next("Set them with payroll.set_settings (Land, Umlage U1).")
        .next_de("Lohneinstellungen setzen (Land, Umlage U1)")
    })?)
    .map_err(internal)?;
    // A Kirchensteuer rate the rule data only propose is used once the person confirmed it.
    let satz: Option<Decimal> = sqlx::query_scalar(
        "select satz from lohn_kirchensteuersatz where betrieb_id = $1 and jahr = $2 and land = $3
          order by angelegt_am desc limit 1",
    )
    .bind(b)
    .bind(m.year())
    .bind(&einstellungen.land)
    .fetch_optional(ctx.db())
    .await?;
    if let Some(x) = satz {
        werte.bestaetigen(&format!("kirchensteuer.satz.{}", einstellungen.land), x);
    }
    let rows: Vec<(Uuid, i32, String, Value)> = sqlx::query_as(
        "select a.id, a.personalnummer, a.name, s.daten from arbeitnehmer a
           join lateral (select daten from arbeitnehmer_stand where arbeitnehmer_id = a.id and gueltig_ab <= $2
                         order by gueltig_ab desc, nr desc limit 1) s on true
         where a.betrieb_id = $1 order by a.personalnummer",
    )
    .bind(b)
    .bind(stichtag.unwrap_or(ende))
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
        if s.art == Art::Minijob {
            let grenze = werte.d("minijob.geringfuegigkeitsgrenze")?;
            let alle = staende(ctx, id).await?;
            let (n, zu_hoch) = crate::minijob::ueberschreitungen(&minijob_entgelte(&alle), m, grenze);
            if n > 2 || zu_hoch {
                minijob_warnung(ctx, n, grenze);
                return Err(Error::new(
                    Code::Conflict,
                    format!("{name}: the Minijob pay lies above the Geringfügigkeitsgrenze in {n} months of the Zeitjahr; the kind of the Beschäftigung is to be checked first."),
                )
                .de(format!("{name}: Das Minijob-Entgelt liegt im Zeitjahr in {n} Monaten über der Geringfügigkeitsgrenze; zuerst ist die Art der Beschäftigung zu prüfen."))
                .next("Change the kind (Angestellte, also in the Übergangsbereich) from the day the Minijob ended.")
                .next_de("Art der Beschäftigung ab dem Ende des Minijobs ändern (Angestellte, auch im Übergangsbereich)"));
            }
            if s.arbeitslohn > grenze {
                return Err(Error::new(
                    Code::Validation,
                    format!(
                        "{name}: a Minijob month above the Geringfügigkeitsgrenze is not settled in the product yet."
                    ),
                )
                .de(format!(
                    "{name}: Ein Minijob-Monat über der Geringfügigkeitsgrenze wird im Produkt noch nicht abgerechnet."
                ))
                .next("Settle this month outside the product for now.")
                .next_de("Diesen Monat vorerst außerhalb des Produkts abrechnen"));
            }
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
                    .next("Record its rates (krankenkasse.create with gueltig_ab).")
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
            von_rv_befreit: s.rv_befreit_ab().is_some_and(|ab| ab <= m),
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
    // The Kirchensteuer method is a fact the Abrechnung states once beside the amount (the screen),
    // not a warning of every run.
    let vpg = d.werte.untergrenze("sv.versicherungspflichtgrenze_jahr")?;
    for o in &m.offen {
        let name = d
            .personen
            .iter()
            .find(|p| Some(p.3.nr) == o.person)
            .map_or("", |p| p.1.as_str());
        ctx.warn(
            "payroll_part_open",
            &format!("{name}: {} not computed. {}", o.part, o.message),
            &format!(
                "{name}: {} nicht berechnet. {}",
                o.part,
                o.message_de.as_deref().unwrap_or(&o.message)
            ),
        );
    }
    for (_, name, _, p) in d
        .personen
        .iter()
        .filter(|p| m.ueber_versicherungspflichtgrenze.contains(&p.3.nr))
    {
        let _ = p;
        ctx.warn(
            "versicherungspflichtgrenze_exceeded",
            &format!("{name}: the regular yearly pay lies above the Versicherungspflichtgrenze of {vpg} euro; the duty may end with the year (§ 6 Abs. 1 Nr. 1, Abs. 4 SGB V). The status is not changed."),
            &format!("{name}: Das regelmäßige Jahresarbeitsentgelt liegt über der Versicherungspflichtgrenze von {vpg} Euro; die Pflicht kann mit Ablauf des Jahres enden (§ 6 Abs. 1 Nr. 1, Abs. 4 SGB V). Der Status wird nicht geändert."),
        );
    }
    Ok(m)
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct VorschauAusgabe {
    #[serde(rename = "month")]
    pub monat: String,
    #[serde(rename = "persons")]
    pub personen: Vec<(Uuid, String)>,
    #[serde(rename = "result")]
    pub ergebnis: Monat,
    pub totals: PayrollTotals,
    /// Konto per Funktion as the run would post.
    pub konten: Vec<(Funktion, String)>,
}

/// The Konto of each Funktion from the payroll rule data (`konto.<Kategorie>`), checked against the
/// Kontenplan; a missing one refuses and names the Kategorie.
pub(crate) fn konten(
    w: &Werte,
    plan: &journal::Plan,
    funktionen: &[Funktion],
) -> Result<Vec<(Funktion, String)>, Error> {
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
    const NAME: &'static str = "payroll_run.preview";
    const DESCRIPTION: &'static str = "The payroll month for every Arbeitnehmer employed in it, gross to net with every step, the Beitragsnachweise, the Kennzahlen of the Lohnsteuer-Anmeldung and the Buchungen it would post; refused with what stands in the way.";
    const KIND: Kind = Kind::Query;
    type Payload = MonatPayload;
    type Output = VorschauAusgabe;
    async fn handle(p: MonatPayload, ctx: &mut Ctx) -> Result<VorschauAusgabe, Error> {
        let d = daten(ctx, p.betrieb_id, &p.monat).await?;
        let ergebnis = rechnen(ctx, &d)?;
        elstam_warnen(ctx, &d, monatsende(d.monat)).await?;
        let plan = journal::plan(ctx, d.betrieb, monatsende(d.monat), false).await?;
        let mut f: Vec<Funktion> = ergebnis.buchungen.iter().map(|z| z.funktion).collect();
        f.sort();
        f.dedup();
        Ok(VorschauAusgabe {
            totals: PayrollTotals::of(
                &serde_json::to_value(&ergebnis).map_err(|e| Error::new(Code::Internal, e.to_string()))?,
            ),
            monat: p.monat,
            personen: d.personen.iter().map(|p| (p.0, p.1.clone())).collect(),
            konten: konten(&d.werte, &plan, &f)?,
            ergebnis,
        })
    }
}

/// Nobody of the Betrieb is employed in the month (a month without wages); false when the month
/// cannot be read.
pub(crate) async fn niemand_beschaeftigt(ctx: &mut Ctx, betrieb: Uuid, monat: &str) -> bool {
    daten(ctx, Some(betrieb), monat)
        .await
        .is_ok_and(|d| d.personen.is_empty())
}

/// The Beitragsnachweise of a month computed from the states valid on `stichtag`: Gesamtsumme per
/// Einzugsstelle.
pub(crate) async fn erwartete_beitraege(
    ctx: &mut Ctx,
    betrieb: Uuid,
    monat: &str,
    stichtag: NaiveDate,
) -> Result<std::collections::BTreeMap<String, Decimal>, Error> {
    let d = daten_am(ctx, Some(betrieb), monat, Some(stichtag)).await?;
    let personen: Vec<Person> = d.personen.iter().map(|p| p.3.clone()).collect();
    let m = monat::abrechnen(&d.werte, &d.einstellungen.land, &personen)?;
    // The Lohnsteuer does not change a Beitragsnachweis; an open contribution does.
    if let Some(o) = m.offen.iter().find(|o| o.part != "Lohnsteuer") {
        return Err(o.error());
    }
    Ok(crate::schaetzung::gesamtsummen(&m.beitragsnachweise))
}

pub(crate) async fn aktiver_lauf(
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
    #[serde(rename = "month")]
    pub monat: String,
    /// The day of the Lohnzahlung, inside the month it settles; never assumed.
    pub lohnzahlung: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Abgerechnet {
    pub lohnlauf_id: Uuid,
    pub beleg_id: Uuid,
    pub buchungen: Vec<Uuid>,
    #[serde(rename = "result")]
    pub ergebnis: Monat,
}

pub struct Abrechnen;

impl Command for Abrechnen {
    const NAME: &'static str = "payroll_run.finalize";
    const DESCRIPTION: &'static str = "Settle a month in one transaction: store every Abrechnung with its inputs and rule data, post the Buchungen on the day of the Lohnzahlung with the Lohnjournal as Eigenbeleg. One run per Betrieb and month; a mistake is answered by payroll_run.correct.";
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
        elstam_warnen(ctx, &d, p.lohnzahlung).await?;
        if aktiver_lauf(ctx, d.betrieb, d.monat).await?.is_some() {
            return Err(Error::new(Code::Conflict, format!("{} is settled already", p.monat))
                .de(format!("{} ist schon abgerechnet.", p.monat))
                .next("Lauf korrigieren (payroll_run.correct), then settle again.")
                .next_de("Lauf korrigieren"));
        }
        if d.personen.is_empty() {
            return Err(Error::new(Code::Validation, "nobody is employed in this month")
                .de("In diesem Monat ist niemand beschäftigt."));
        }
        let ergebnis = rechnen(ctx, &d)?;
        // A month with a part left open is neither posted nor announced (payroll_run.preview shows
        // what is computed).
        if let Some(o) = ergebnis.offen.first() {
            return Err(o.error());
        }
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
        crate::dokumente::ablegen(ctx, id, d.monat, &d.personen, &ergebnis.abrechnungen).await?;
        // Under a Beitragsschätzung: the Restbeitrag of the previous month is owed with this one.
        crate::schaetzung::schaetzung(ctx, d.betrieb, d.monat).await?;
        Ok(Abgerechnet {
            lohnlauf_id: id,
            beleg_id: beleg,
            buchungen,
            ergebnis,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnKorrigiert")]
pub struct Korrigiert {
    pub lohnlauf_id: Uuid,
    pub storno: Vec<Uuid>,
}

pub struct Korrigieren;

impl Command for Korrigieren {
    const NAME: &'static str = "payroll_run.correct";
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
                .de(format!("{} ist nicht abgerechnet.", Sprache::De.monat(m)))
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
        if crate::anmeldung::gemeldet(ctx, b, m).await? {
            ctx.warn(
                "period_already_filed",
                "The Lohnsteuer-Anmeldung of this period is transmitted; once the month is settled again, check and release its Berichtigung.",
                "Die Lohnsteuer-Anmeldung dieses Zeitraums ist übermittelt; sobald der Monat neu abgerechnet ist, ihre Berichtigung prüfen und freigeben.",
            );
        }
        Ok(Korrigiert {
            lohnlauf_id: id,
            storno,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnLauf")]
pub struct Lauf {
    pub lohnlauf_id: Uuid,
    #[serde(rename = "month")]
    pub monat: String,
    pub lohnzahlung: NaiveDate,
    #[serde(rename = "replaced")]
    pub ersetzt: bool,
    pub beleg_id: Uuid,
    pub buchungen: Vec<Uuid>,
    #[serde(rename = "result")]
    pub ergebnis: Value,
    pub totals: PayrollTotals,
}

/// The month's sums over every Abrechnung.
#[derive(Default, Serialize, schemars::JsonSchema)]
pub struct PayrollTotals {
    pub gross: Decimal,
    pub lohnsteuer: Decimal,
    pub solidaritaetszuschlag: Decimal,
    pub kirchensteuer: Decimal,
    pub employee_share: Decimal,
    pub net_pay: Decimal,
    pub total_costs: Decimal,
}

impl PayrollTotals {
    /// Over `abrechnungen` of a month as stored (a run stores its result as JSON).
    pub fn of(ergebnis: &Value) -> Self {
        let mut t = Self::default();
        for a in ergebnis["abrechnungen"].as_array().into_iter().flatten() {
            let d = |k: &str| {
                a[k].as_str()
                    .and_then(|s| s.parse::<Decimal>().ok())
                    .unwrap_or_default()
            };
            t.gross += d("brutto");
            t.lohnsteuer += d("lohnsteuer");
            t.solidaritaetszuschlag += d("solidaritaetszuschlag");
            t.kirchensteuer += d("kirchensteuer");
            t.employee_share += d("arbeitnehmeranteil");
            t.net_pay += d("nettolohn");
            t.total_costs += d("gesamtkosten");
        }
        t
    }
}

pub struct LaufLesen;

impl Command for LaufLesen {
    const NAME: &'static str = "payroll_run.get";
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
                totals: PayrollTotals::of(&ergebnis),
                ergebnis,
            })
            .collect())
    }
}

// ---------- lohnsteuer_anmeldung.period_proposal ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "LohnVorschlagPayload")]
#[serde(deny_unknown_fields)]
pub struct VorschlagPayload {
    /// The calendar year the Anmeldungszeitraum is for.
    #[serde(rename = "year")]
    pub jahr: i32,
    pub grundlage: crate::monat::Grundlage,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnVorschlag")]
pub struct Vorschlag {
    pub massgebende_lohnsteuer: Decimal,
    #[serde(rename = "proposal")]
    pub vorschlag: Anmeldungszeitraum,
}

pub struct ZeitraumVorschlag;

impl Command for ZeitraumVorschlag {
    const NAME: &'static str = "lohnsteuer_anmeldung.period_proposal";
    const DESCRIPTION: &'static str = "The Lohnsteuer-Anmeldungszeitraum the limits of § 41a Abs. 2 EStG give for a year from the Lohnsteuer of the previous year; a proposal the person confirms with payroll.set_settings.";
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

// ---------- the master data as read (screens and agents) ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LohnBetriebPayload")]
pub struct BetriebPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct StandAb {
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub stand: Stand,
    /// Beitragsgruppe and Personengruppe derived from the answers; none without a duty to report.
    pub keys: Option<crate::schluessel::SvKeys>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ArbeitnehmerZeile {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    pub personalnummer: i32,
    pub name: String,
    /// Every state with its valid-from day, oldest first; the last is the newest.
    pub staende: Vec<StandAb>,
    /// The account of the net wages (employee.set_bank_details).
    pub iban: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ArbeitnehmerListeAusgabe {
    #[serde(rename = "employee")]
    pub arbeitnehmer: Vec<ArbeitnehmerZeile>,
}

pub struct ArbeitnehmerListe;

impl Command for ArbeitnehmerListe {
    const NAME: &'static str = "employee.list";
    const DESCRIPTION: &'static str =
        "The Arbeitnehmer of a Betrieb by Personalnummer, each with every state and its valid-from day.";
    const KIND: Kind = Kind::Query;
    type Payload = BetriebPayload;
    type Output = ArbeitnehmerListeAusgabe;
    async fn handle(p: BetriebPayload, ctx: &mut Ctx) -> Result<ArbeitnehmerListeAusgabe, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let rows: Vec<(Uuid, i32, String, NaiveDate, Value)> = sqlx::query_as(
            "select a.id, a.personalnummer, a.name, s.gueltig_ab, s.daten from arbeitnehmer a
               join (select distinct on (arbeitnehmer_id, gueltig_ab) * from arbeitnehmer_stand
                      order by arbeitnehmer_id, gueltig_ab, nr desc) s on s.arbeitnehmer_id = a.id
              where a.betrieb_id = $1 order by a.personalnummer, s.gueltig_ab",
        )
        .bind(b)
        .fetch_all(ctx.db())
        .await?;
        let mut arbeitnehmer: Vec<ArbeitnehmerZeile> = Vec::new();
        for (id, nr, name, ab, d) in rows {
            let stand: Stand = serde_json::from_value(d).map_err(internal)?;
            let gruppe = match stand.art {
                Art::Minijob => werte(ctx, ab.max(stand.beginn))
                    .await
                    .ok()
                    .and_then(|w| w.s("minijob.personengruppe").ok()),
                _ => None,
            };
            let stand = StandAb {
                gueltig_ab: ab,
                keys: crate::schluessel::keys(&stand, gruppe.as_deref()),
                stand,
            };
            match arbeitnehmer.last_mut() {
                Some(z) if z.arbeitnehmer_id == id => z.staende.push(stand),
                _ => arbeitnehmer.push(ArbeitnehmerZeile {
                    arbeitnehmer_id: id,
                    personalnummer: nr,
                    name,
                    staende: vec![stand],
                    iban: None,
                }),
            }
        }
        for a in &mut arbeitnehmer {
            a.iban = crate::zahlung::iban_person(ctx, a.arbeitnehmer_id).await?;
        }
        Ok(ArbeitnehmerListeAusgabe { arbeitnehmer })
    }
}

pub use decuma_commands::chain::Leer;

#[derive(Serialize, schemars::JsonSchema)]
pub struct KrankenkasseZeile {
    pub krankenkasse_id: Uuid,
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub name: String,
    pub betriebsnummer: String,
    pub sitz_land: String,
    pub zusatzbeitragssatz: Decimal,
    pub umlagesatz_u1: Decimal,
    pub umlagesatz_u2: Decimal,
    pub iban: Option<String>,
    pub lastschriftmandat: bool,
    pub knappschaft: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct KrankenkassenAusgabe {
    pub krankenkassen: Vec<KrankenkasseZeile>,
}

pub struct KrankenkasseListe;

impl Command for KrankenkasseListe {
    const NAME: &'static str = "krankenkasse.list";
    const DESCRIPTION: &'static str = "The Krankenkassen of the Mandant as Einzugsstellen, each in its newest state.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = KrankenkassenAusgabe;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<KrankenkassenAusgabe, Error> {
        type Row = (
            Uuid,
            NaiveDate,
            String,
            String,
            String,
            Decimal,
            Decimal,
            Decimal,
            Option<String>,
            bool,
            bool,
        );
        let rows: Vec<Row> = sqlx::query_as(
            "select * from (select distinct on (id) id, gueltig_ab, name, betriebsnummer, sitz_land,
                    zusatzbeitragssatz, umlagesatz_u1, umlagesatz_u2, iban, lastschriftmandat, knappschaft from krankenkasse
              order by id, gueltig_ab desc, angelegt_am desc) k order by name",
        )
        .fetch_all(ctx.db())
        .await?;
        let krankenkassen = rows
            .into_iter()
            .map(
                |(id, ab, name, bnr, land, zb, u1, u2, iban, lastschriftmandat, knappschaft)| KrankenkasseZeile {
                    krankenkasse_id: id,
                    gueltig_ab: ab,
                    name,
                    betriebsnummer: bnr,
                    sitz_land: land,
                    zusatzbeitragssatz: zb,
                    umlagesatz_u1: u1,
                    umlagesatz_u2: u2,
                    iban,
                    lastschriftmandat,
                    knappschaft,
                },
            )
            .collect();
        Ok(KrankenkassenAusgabe { krankenkassen })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct EinstellungAb {
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    #[serde(rename = "settings")]
    pub einstellungen: Einstellungen,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnEinstellungen")]
pub struct EinstellungenAusgabe {
    pub betrieb_id: Uuid,
    /// Every state with its valid-from day, oldest first.
    pub staende: Vec<EinstellungAb>,
    /// The preset of the lohnsteuerliche Betriebsstätte: Finanzamt and Steuernummer of the Mandant.
    pub mandant_finanzamt: Option<String>,
    pub mandant_steuernummer: Option<String>,
}

pub struct EinstellungenLesen;

impl Command for EinstellungenLesen {
    const NAME: &'static str = "payroll.settings";
    const DESCRIPTION: &'static str = "The payroll settings of a Betrieb with their valid-from days and the Mandant's Finanzamt and Steuernummer as the preset of the one lohnsteuerliche Betriebsstätte.";
    const KIND: Kind = Kind::Query;
    type Payload = BetriebPayload;
    type Output = EinstellungenAusgabe;
    async fn handle(p: BetriebPayload, ctx: &mut Ctx) -> Result<EinstellungenAusgabe, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let rows: Vec<(NaiveDate, Value)> = sqlx::query_as(
            "select gueltig_ab, daten from lohn_einstellung where betrieb_id = $1 order by gueltig_ab, angelegt_am",
        )
        .bind(b)
        .fetch_all(ctx.db())
        .await?;
        let (mandant_finanzamt, mandant_steuernummer): (Option<String>, Option<String>) =
            sqlx::query_as("select finanzamt, steuernummer from mandant")
                .fetch_optional(ctx.db())
                .await?
                .unwrap_or_default();
        Ok(EinstellungenAusgabe {
            betrieb_id: b,
            staende: rows
                .into_iter()
                .map(|(gueltig_ab, d)| {
                    Ok(EinstellungAb {
                        gueltig_ab,
                        einstellungen: serde_json::from_value(d).map_err(internal)?,
                    })
                })
                .collect::<Result<_, Error>>()?,
            mandant_finanzamt,
            mandant_steuernummer,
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
            assert!(
                decuma_mandant::richtlinie::rechte_fuer(&e).contains(&"lohn"),
                "{}",
                e.name
            );
            // With the flag `eric` off no payroll surface mentions a certificate (#133).
            assert!(!e.description.contains("Zertifikat"), "{}", e.name);
        }
        // The Freigabe of the Lohnsteuer-Anmeldung: a human of the Mandant with the second factor.
        let f = super::commands()
            .into_iter()
            .find(|e| e.name == "lohnsteuer_anmeldung.release")
            .unwrap();
        assert!(f.human_inhaber_only && f.zweiter_faktor);
        for e in decuma_mandant::commands()
            .iter()
            .chain(decuma_buchhaltung::commands().iter())
        {
            assert!(!decuma_mandant::richtlinie::ist_lohn(e.name), "{}", e.name);
        }
    }
}
