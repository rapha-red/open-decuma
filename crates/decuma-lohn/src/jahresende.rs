//! Prepared values a person types into an official portal (#133 blocks 7 and 8): the
//! Lohnsteuerbescheinigung per person and year by the numbers of the Muster 2026 (kb
//! lohn/lohnsteuer-anmeldung-und-bescheinigungen.md, "Lohnsteuerbescheinigung"), and the reports
//! for the SV-Meldeportal (kb lohn/meldungen-zur-sozialversicherung.md): Beitragsnachweis per
//! Einzugsstelle and month, Anmeldung, Abmeldung, Jahresmeldung. The product transmits none of them
//! and feeds no portal; `sv_meldung.record` records that the person did.

use chrono::{Datelike, Days, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::Uuid;
use decuma_mandant::fristen;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::befehle::{Stand, betrieb};
use crate::zahlung::{d, einstellungen, einzugsstelle};

/// Active runs of a calendar year: month, Lohnzahlung, result, inputs.
async fn laeufe(ctx: &mut Ctx, b: Uuid, jahr: i32) -> Result<Vec<(NaiveDate, Value, Value)>, Error> {
    Ok(sqlx::query_as(
        "select l.monat, l.ergebnis, l.eingaben from lohnlauf l where l.betrieb_id = $1
           and l.monat >= make_date($2, 1, 1) and l.monat <= make_date($2, 12, 1)
           and not exists (select 1 from lohnlauf_korrektur k where k.lohnlauf_id = l.id) order by l.monat",
    )
    .bind(b)
    .bind(jahr)
    .fetch_all(ctx.db())
    .await?)
}

fn abrechnung(e: &Value, nr: i32) -> Option<&Value> {
    e["abrechnungen"]
        .as_array()?
        .iter()
        .find(|a| a["nr"].as_i64() == Some(nr as i64))
}

/// Sum of a side (`arbeitnehmer`, `arbeitgeber`, `bemessungsgrundlage`) over the branches named.
fn zweig(a: &Value, seite: &str, namen: &[&str]) -> Decimal {
    a["beitraege"]["zeilen"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|z| namen.iter().any(|n| z["zweig"] == *n))
        .map(|z| d(&z[seite]))
        .sum()
}

fn euro(x: Decimal) -> String {
    format!("{:.2}", x).replace('.', ",")
}

fn tag(x: NaiveDate) -> String {
    x.format("%d.%m.%Y").to_string()
}

// ---------- lohnsteuerbescheinigung.get ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LohnsteuerbescheinigungPayload")]
pub struct LsbPayload {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    #[serde(rename = "year")]
    pub jahr: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnsteuerbescheinigungZeile")]
pub struct LsbZeile {
    /// The number of the official Muster.
    pub nr: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    /// None: the person enters it from `bestandteile` (see `rueckfrage`).
    #[serde(rename = "amount")]
    pub betrag: Option<Decimal>,
    pub bestandteile: Vec<(String, Decimal)>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Lohnsteuerbescheinigung {
    #[serde(rename = "employee_id")]
    pub arbeitnehmer_id: Uuid,
    pub personalnummer: i32,
    pub name: String,
    #[serde(rename = "year")]
    pub jahr: i32,
    /// Bescheinigungszeitraum (number 1).
    pub von: NaiveDate,
    pub bis: NaiveDate,
    /// The Lohnsteuerabzugsmerkmale of the last Lohnzahlungszeitraum.
    pub merkmale: crate::lohnsteuer::Merkmale,
    #[serde(rename = "date_of_birth")]
    pub geburtsdatum: Option<NaiveDate>,
    pub finanzamt: Option<String>,
    pub steuernummer: Option<String>,
    /// Last day of February of the next year, moved past a weekend or holiday (§ 93c Abs. 1 Nr. 1,
    /// § 108 Abs. 3 AO).
    pub frist: NaiveDate,
    #[serde(rename = "rows")]
    pub zeilen: Vec<LsbZeile>,
    /// A neutral question for the numbers shown by their parts.
    #[serde(rename = "question")]
    pub rueckfrage: Option<String>,
}

pub struct LsbLesen;

impl Command for LsbLesen {
    const NAME: &'static str = "lohnsteuerbescheinigung.get";
    const DESCRIPTION: &'static str = "The values of the Lohnsteuerbescheinigung of an Arbeitnehmer for a calendar year from the Lohnkonto, by the numbers of the official Muster, with its Frist: prepared values for the person to enter; the product transmits nothing.";
    const KIND: Kind = Kind::Query;
    type Payload = LsbPayload;
    type Output = Lohnsteuerbescheinigung;
    async fn handle(p: LsbPayload, ctx: &mut Ctx) -> Result<Lohnsteuerbescheinigung, Error> {
        let sp = ctx.sprache;
        let a: Option<(i32, String, Uuid)> =
            sqlx::query_as("select personalnummer, name, betrieb_id from arbeitnehmer where id = $1")
                .bind(p.arbeitnehmer_id)
                .fetch_optional(ctx.db())
                .await?;
        let (nr, name, b) = a.ok_or_else(|| {
            Error::new(Code::NotFound, "no such Arbeitnehmer").de("Diesen Arbeitnehmer gibt es nicht.")
        })?;
        let mut monate = Vec::new();
        let mut pauschal = false;
        let mut stand: Option<Stand> = None;
        let mut jahr = Vec::new();
        for (m, e, ein) in laeufe(ctx, b, p.jahr).await? {
            let Some(x) = abrechnung(&e, nr) else { continue };
            if !x["minijob"].is_null() {
                pauschal = true;
                continue;
            }
            monate.push(m);
            stand = ein["personen"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|q| q["arbeitnehmer_id"] == p.arbeitnehmer_id.to_string())
                .and_then(|q| serde_json::from_value(q["stand"].clone()).ok())
                .or(stand);
            jahr.push(x.clone());
        }
        let (Some(erster), Some(letzter), Some(stand)) = (monate.first(), monate.last(), stand) else {
            return Err(if pauschal {
                Error::new(
                    Code::Validation,
                    "flat-rate taxed pay gets no Lohnsteuerbescheinigung (§ 41b Abs. 6 EStG)",
                )
                .de("Für pauschal besteuerten Arbeitslohn entsteht keine Lohnsteuerbescheinigung (§ 41b Abs. 6 EStG).")
            } else {
                Error::new(Code::NotFound, format!("no settled month of {} in {}", name, p.jahr))
                    .de(format!("Für {name} ist in {} kein Monat abgerechnet.", p.jahr))
            });
        };
        let bis = crate::befehle::monatsende(*letzter);
        let e = einstellungen(ctx, b, bis).await?;
        let (fa, st): (Option<String>, Option<String>) = sqlx::query_as("select finanzamt, steuernummer from mandant")
            .fetch_optional(ctx.db())
            .await?
            .unwrap_or_default();
        let land: Option<fristen::Land> = e
            .as_ref()
            .and_then(|e| serde_json::from_value(Value::String(e.land.clone())).ok());
        let feb = NaiveDate::from_ymd_opt(p.jahr + 1, 3, 1).unwrap().pred_opt().unwrap();
        let kalender = fristen::kalender(ctx).await?;
        let k = kalender.iter().find(|k| k.ab <= feb && feb <= k.bis);
        let frist = fristen::verschieben(feb, k.zip(land)).0;
        let pflicht = matches!(
            stand.sv.krankenversicherung,
            crate::sv::Krankenversicherung::Pflicht | crate::sv::Krankenversicherung::Keine
        );
        let (zeilen, teile) = nummern(&jahr, stand.lohnsteuer.konfession.is_some(), pflicht);
        Ok(Lohnsteuerbescheinigung {
            arbeitnehmer_id: p.arbeitnehmer_id,
            personalnummer: nr,
            name,
            jahr: p.jahr,
            von: *erster,
            bis,
            geburtsdatum: stand.geburtsdatum,
            merkmale: stand.lohnsteuer,
            finanzamt: e.as_ref().and_then(|e| e.lohnsteuer_finanzamt.clone()).or(fa),
            steuernummer: e.and_then(|e| e.lohnsteuer_steuernummer).or(st),
            frist,
            zeilen,
            rueckfrage: teile.then(|| {
                sp.pick(
                    "For a voluntarily or privately insured person numbers 25 and 26 show their parts apart. Which parts belong into the number depends on your case: enter the number from these parts, and ask the Finanzamt of the Betriebsstätte if in doubt.",
                    "Bei freiwillig oder privat Versicherten zeigen die Nummern 25 und 26 ihre Teile getrennt. Welche Teile in die Nummer gehören, hängt von deinem Fall ab: trag die Nummer aus diesen Teilen ein und frag im Zweifel beim Betriebsstättenfinanzamt nach.",
                )
                .into()
            }),
        })
    }
}

/// Numbers 3 to 6 and 22 to 27 of the Lohnsteuerbescheinigung from the Abrechnungen of the year
/// as stored (kb lohn/lohnsteuer-anmeldung-und-bescheinigungen.md, "Lohnsteuerbescheinigung",
/// BMF-Schreiben of 05.09.2024): yearly sums; a number without an amount stays empty, never 0;
/// number 6 only with a Kirchensteuermerkmal; 24 empty for the compulsorily insured; 25 with the
/// Zusatzbeitrag, 26 with the Beitragszuschlag für Kinderlose (§ 58 Abs. 1 Satz 3 SGB XI);
/// Umlagen nowhere. For a voluntarily or privately insured person (`pflichtversichert` false) 25
/// and 26 are shown by their parts and the second value says a Rückfrage is due. The product has no
/// input for tax-free pay, refunded contributions or Versorgungsbezüge, the other cases of the
/// Rückfrage.
pub fn nummern(jahr: &[Value], kirchensteuer: bool, pflichtversichert: bool) -> (Vec<LsbZeile>, bool) {
    let summe = |f: &dyn Fn(&Value) -> Decimal| jahr.iter().map(f).sum::<Decimal>();
    let an = |namen: &'static [&'static str]| summe(&|a| zweig(a, "arbeitnehmer", namen));
    let z = |nr: &str, bez: &str, betrag: Decimal| LsbZeile {
        nr: nr.into(),
        bezeichnung: bez.into(),
        betrag: Some(betrag),
        bestandteile: vec![],
    };
    let (kv, zb, pv, kl) = (
        an(&["Krankenversicherung"]),
        an(&["Zusatzbeitrag"]),
        an(&["Pflegeversicherung"]),
        an(&["ZuschlagKinderlose"]),
    );
    let mut zeilen = vec![
        z(
            "3",
            "Bruttoarbeitslohn einschl. Sachbezüge",
            summe(&|a| d(&a["brutto"])),
        ),
        z("4", "Einbehaltene Lohnsteuer von 3.", summe(&|a| d(&a["lohnsteuer"]))),
        z(
            "5",
            "Einbehaltener Solidaritätszuschlag von 3.",
            summe(&|a| d(&a["solidaritaetszuschlag"])),
        ),
    ];
    if kirchensteuer {
        zeilen.push(z(
            "6",
            "Einbehaltene Kirchensteuer des Arbeitnehmers von 3.",
            summe(&|a| d(&a["kirchensteuer"])),
        ));
    }
    let rv_ag = summe(&|a| zweig(a, "arbeitgeber", &["Rentenversicherung"]));
    if !rv_ag.is_zero() {
        zeilen.push(z("22a", "Arbeitgeberanteil zur gesetzlichen Rentenversicherung", rv_ag));
    }
    let rv_an = an(&["Rentenversicherung"]);
    if !rv_an.is_zero() {
        zeilen.push(z(
            "23a",
            "Arbeitnehmeranteil zur gesetzlichen Rentenversicherung",
            rv_an,
        ));
    }
    let mut teile = false;
    for (nr, bez, x, y, nx, ny) in [
        (
            "25",
            "Arbeitnehmerbeiträge zur gesetzlichen Krankenversicherung",
            kv,
            zb,
            "allgemeiner Beitrag",
            "Zusatzbeitrag",
        ),
        (
            "26",
            "Arbeitnehmerbeiträge zur sozialen Pflegeversicherung",
            pv,
            kl,
            "Beitrag",
            "Beitragszuschlag für Kinderlose",
        ),
    ] {
        if (x + y).is_zero() {
            continue;
        }
        teile |= !pflichtversichert;
        zeilen.push(LsbZeile {
            nr: nr.into(),
            bezeichnung: bez.into(),
            betrag: pflichtversichert.then_some(x + y),
            bestandteile: vec![(nx.into(), x), (ny.into(), y)],
        });
    }
    let av = an(&["Arbeitslosenversicherung"]);
    if !av.is_zero() {
        zeilen.push(z("27", "Arbeitnehmerbeiträge zur Arbeitslosenversicherung", av));
    }
    (zeilen, teile)
}

// ---------- SV-Meldeportal ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "SvMeldungsart")]
pub enum SvArt {
    Beitragsnachweis,
    Anmeldung,
    Abmeldung,
    Jahresmeldung,
    Sofortmeldung,
    /// The exemption of a Minijob from the pension insurance.
    RvExemption,
    UvJahresmeldung,
    /// The Lohnnachweis to the Unfallversicherungsträger.
    Lohnnachweis,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "SvMeldungFeld")]
pub struct SvFeld {
    pub feld: String,
    /// None: the product does not hold it; the person enters it in the portal.
    pub wert: Option<String>,
    /// A proposal the person confirms before typing it (see the report's `rueckfrage`).
    #[serde(rename = "proposal")]
    pub vorschlag: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SvMeldung {
    /// Stable key: `bn-<YYYY-MM>-<Einzugsstelle>`, `an-<arbeitnehmer_id>`, `ab-<arbeitnehmer_id>`,
    /// `jm-<jahr>-<arbeitnehmer_id>`.
    pub schluessel: String,
    #[serde(rename = "kind")]
    pub art: SvArt,
    #[serde(rename = "title")]
    pub titel: String,
    /// The form of the SV-Meldeportal.
    pub formular: String,
    pub empfaenger: String,
    pub frist: Option<NaiveDate>,
    /// The norm of the report and its Frist.
    pub norm: String,
    pub felder: Vec<SvFeld>,
    /// What the person settles before typing: a proposed value to confirm, a value to enter.
    #[serde(rename = "question")]
    pub rueckfrage: Option<String>,
    pub vermerk: Option<Vermerk>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "SvMeldungVermerk")]
pub struct Vermerk {
    pub vermerk_id: Uuid,
    pub am: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SvMeldungen {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub meldungen: Vec<SvMeldung>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "SvMeldungListePayload")]
pub struct SvListePayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "year")]
    pub jahr: i32,
}

fn feld(f: &str, w: Option<String>) -> SvFeld {
    SvFeld {
        feld: f.into(),
        wert: w,
        vorschlag: false,
    }
}

/// The Arbeitsentgelt of a report in full euro: cents above 49 up, below 50 down (§ 5 Abs. 4
/// DEÜV), applied to the sum of the period (kb lohn/meldungen-zur-sozialversicherung.md,
/// "Gemeldetes Arbeitsentgelt und Meldezeitraum").
pub fn entgelt_melden(summe: Decimal) -> Decimal {
    summe.round_dp_with_strategy(0, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
}

/// The Entgelt a report proposes: the pension base of the period (the run capped it monthly),
/// rounded; none without pension insurance (`rv_basis` zero), where the kb holds no rule.
pub fn meldung_entgelt(rv_basis: Decimal) -> Option<Decimal> {
    (!rv_basis.is_zero()).then(|| entgelt_melden(rv_basis))
}

/// A report on a person in a calendar year: Abgabegrund, period (no end for an Anmeldung) and
/// Frist (§§ 6, 8, 10 DEÜV; six weeks with the same weekday, § 26 SGB X with §§ 187, 188 BGB).
#[derive(Debug, PartialEq, Eq)]
pub struct Personenmeldung {
    pub art: SvArt,
    pub grund: &'static str,
    pub von: NaiveDate,
    pub bis: Option<NaiveDate>,
    pub frist: NaiveDate,
}

/// The Anmeldung, Abmeldung or Jahresmeldung due for a person employed from `beginn` to `ende` in
/// `jahr` (`dezember`: a run of December is settled). An Abmeldung within the year replaces the
/// Jahresmeldung; a period covers at most the calendar year (§ 5 Abs. 3 DEÜV).
pub fn personenmeldungen(
    jahr: i32,
    beginn: NaiveDate,
    ende: Option<NaiveDate>,
    dezember: bool,
) -> Vec<Personenmeldung> {
    let jan = NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap();
    let dez = NaiveDate::from_ymd_opt(jahr, 12, 31).unwrap();
    let mut out = vec![];
    if (jan..=dez).contains(&beginn) {
        out.push(Personenmeldung {
            art: SvArt::Anmeldung,
            grund: "10",
            von: beginn,
            bis: None,
            frist: sechs_wochen(beginn),
        });
    }
    let von = beginn.max(jan);
    match ende {
        Some(e) if (jan..=dez).contains(&e) => out.push(Personenmeldung {
            art: SvArt::Abmeldung,
            grund: "30",
            von,
            bis: Some(e),
            frist: sechs_wochen(e),
        }),
        Some(e) if e < dez => {}
        _ if dezember && beginn <= dez => out.push(Personenmeldung {
            art: SvArt::Jahresmeldung,
            grund: "50",
            von,
            bis: Some(dez),
            // § 10 DEÜV: at the latest by 15 February of the following year.
            frist: NaiveDate::from_ymd_opt(jahr + 1, 2, 15).unwrap(),
        }),
        _ => {}
    }
    out
}

impl Personenmeldung {
    pub fn norm(&self) -> &'static str {
        match self.art {
            SvArt::Anmeldung => "§ 28a Abs. 1 Nr. 1 SGB IV, § 6 DEÜV",
            SvArt::Abmeldung => "§ 28a Abs. 1 Nr. 2 SGB IV, § 8 Abs. 1 DEÜV",
            _ => "§ 28a Abs. 2 SGB IV, § 10 DEÜV",
        }
    }
}

/// What ends one reported segment of an employment and starts the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wechsel {
    /// Between Minijob and an employment above the Geringfügigkeitsgrenze (§ 8 Abs. 3 DEÜV).
    Geringfuegigkeit,
    Krankenkasse,
    Beitragsgruppe,
    Personengruppe,
    /// Another change of the duty (a status that starts or ends while the employment goes on).
    Sonstig,
}

impl Wechsel {
    /// The Abgabegrund of the Anmeldung or Abmeldung (Gemeinsames Rundschreiben, Anlage 1; kb
    /// meldungen-zur-sozialversicherung.md, "Abgabegründe"); none where the kb does not settle
    /// which key applies: the person chooses it in the portal.
    pub fn grund(self, anmeldung: bool) -> Option<&'static str> {
        match (self, anmeldung) {
            (Wechsel::Krankenkasse, true) => Some("11"),
            (Wechsel::Krankenkasse, false) => Some("31"),
            (Wechsel::Beitragsgruppe, true) => Some("12"),
            (Wechsel::Beitragsgruppe, false) => Some("32"),
            // Anlage 1: a change of the Personengruppe without a change of the Beitragsgruppe.
            (Wechsel::Personengruppe, true) => Some("13"),
            (Wechsel::Personengruppe, false) => Some("33"),
            // Across the Geringfügigkeitsgrenze the Einzugsstelle changes (Minijob-Zentrale and
            // Krankenkasse): 31 and 11 (kb, "Abgabegründe"; case lohn-meld-007).
            (Wechsel::Geringfuegigkeit, true) => Some("11"),
            (Wechsel::Geringfuegigkeit, false) => Some("31"),
            _ => None,
        }
    }
}

/// A segment of an employment with one Einzugsstelle, Beitragsgruppe and Personengruppe.
#[derive(Clone, Debug, PartialEq)]
pub struct Abschnitt {
    pub von: NaiveDate,
    pub bis: Option<NaiveDate>,
    /// The Krankenkasse; None for the Minijob-Zentrale.
    pub einzugsstelle: Option<Uuid>,
    pub minijob: bool,
    pub beitragsgruppe: String,
    pub personengruppe: Option<String>,
    /// How it started: None for the start of the employment.
    pub anfang: Option<Wechsel>,
    /// How it ended: None for the end of the employment (or still running).
    pub folge: Option<Wechsel>,
    /// The day the Frist of the change runs from when it is not `von`: the day the application for
    /// the exemption of a Minijob from the pension insurance reached the employer.
    pub meldetag: Option<NaiveDate>,
}

/// The person has a duty to report in this state (§ 28a SGB IV): a Minijob, or any branch insured
/// by law; a Geschäftsführer who is no Beschäftigter has none.
pub fn meldepflichtig(s: &Stand) -> bool {
    let ohne_sv = s.art == crate::monat::Art::Geschaeftsfuehrer && s.sv.beschaeftigter == Some(false);
    s.art == crate::monat::Art::Minijob
        || (!ohne_sv
            && (s.sv.krankenversicherung != crate::sv::Krankenversicherung::Keine
                || s.sv.rentenversicherung
                || s.sv.arbeitslosenversicherung))
}

/// The reported segments of an employment from its states (by their first day, ordered): a new
/// segment starts where the Einzugsstelle, the Beitragsgruppe, the Personengruppe or the side of
/// the Geringfügigkeitsgrenze changes (§ 12 Abs. 1, § 8 Abs. 3 DEÜV).
pub fn abschnitte(staende: &[(NaiveDate, Stand)]) -> Vec<Abschnitt> {
    // The exemption of a Minijob from the pension insurance applied for after the start splits its
    // state: a change of the Beitragsgruppe from the month of receipt (kb minijob-und-midijob.md).
    // ponytail: splits the state that is current at the exemption only; a later state carries the flag.
    let mut geteilt: Vec<(NaiveDate, Stand, Option<NaiveDate>)> = vec![];
    for (i, (ab, s)) in staende.iter().enumerate() {
        let von = if i == 0 { s.beginn } else { *ab };
        match s
            .rv_befreit_ab()
            .filter(|x| *x > von && s.art == crate::monat::Art::Minijob)
        {
            Some(x) => {
                geteilt.push((
                    *ab,
                    Stand {
                        von_rv_befreit: false,
                        ..s.clone()
                    },
                    None,
                ));
                geteilt.push((x, s.clone(), s.rv_exemption_received_on));
            }
            None => geteilt.push((*ab, s.clone(), None)),
        }
    }
    let mut out: Vec<Abschnitt> = vec![];
    let mut offen = false;
    for (i, (ab, s, meldetag)) in geteilt.iter().enumerate() {
        let von = if i == 0 { s.beginn } else { *ab };
        if !meldepflichtig(s) {
            if offen && let Some(l) = out.last_mut() {
                l.bis = von.pred_opt();
                l.folge = Some(Wechsel::Sonstig);
            }
            offen = false;
            continue;
        }
        let minijob = s.art == crate::monat::Art::Minijob;
        let gruppe = if minijob {
            crate::minijob::beitragsgruppe(
                s.sv.krankenversicherung != crate::sv::Krankenversicherung::Privat,
                s.von_rv_befreit,
            )
        } else {
            crate::sv::beitragsgruppe(&s.sv)
        };
        let neu = Abschnitt {
            von,
            bis: s.ende,
            einzugsstelle: if minijob { None } else { s.krankenkasse_id },
            minijob,
            beitragsgruppe: gruppe,
            personengruppe: s.personengruppe.clone(),
            anfang: None,
            folge: None,
            meldetag: *meldetag,
        };
        match out.last_mut().filter(|_| offen) {
            Some(l) => {
                let w = if l.minijob != neu.minijob {
                    Some(Wechsel::Geringfuegigkeit)
                } else if l.einzugsstelle != neu.einzugsstelle {
                    Some(Wechsel::Krankenkasse)
                } else if l.beitragsgruppe != neu.beitragsgruppe {
                    Some(Wechsel::Beitragsgruppe)
                } else if l.personengruppe != neu.personengruppe {
                    Some(Wechsel::Personengruppe)
                } else {
                    None
                };
                match w {
                    Some(w) => {
                        l.bis = von.pred_opt();
                        l.folge = Some(w);
                        out.push(Abschnitt { anfang: Some(w), ..neu });
                    }
                    None => l.bis = s.ende,
                }
            }
            None => out.push(Abschnitt {
                anfang: (!out.is_empty()).then_some(Wechsel::Sonstig),
                ..neu
            }),
        }
        offen = true;
    }
    out
}

/// The names of the Einzugsstellen of the segments (None: the Minijob-Zentrale).
async fn kassennamen(
    ctx: &mut Ctx,
    teile: &[Abschnitt],
) -> Result<std::collections::HashMap<Option<Uuid>, String>, Error> {
    let mut out = std::collections::HashMap::new();
    out.insert(None, "Minijob-Zentrale".to_string());
    for t in teile {
        if let Some(k) = t.einzugsstelle {
            let n: Option<String> = sqlx::query_scalar(
                "select name from krankenkasse where id = $1 order by gueltig_ab desc, angelegt_am desc limit 1",
            )
            .bind(k)
            .fetch_optional(ctx.db())
            .await?;
            out.insert(Some(k), n.unwrap_or_default());
        }
    }
    Ok(out)
}

/// The UV-Jahresmeldung and the Lohnnachweis of a year: 16 February of the next year (§ 28a Abs. 2a,
/// § 99 Abs. 1 SGB IV).
pub fn uv_frist(jahr: i32) -> NaiveDate {
    NaiveDate::from_ymd_opt(jahr + 1, 2, 16).unwrap()
}

/// The Frist of an Ab- and Anmeldung on a change (§ 12 Abs. 4, § 6 DEÜV): the Lohnzahlung of the
/// first run on or after the day, at the latest six weeks after it.
pub fn aenderung_frist(tag: NaiveDate, laeufe: &[(NaiveDate, Value, Value)]) -> NaiveDate {
    laeufe
        .iter()
        .filter_map(|(_, _, ein)| ein["lohnzahlung"].as_str()?.parse::<NaiveDate>().ok())
        .filter(|l| *l >= tag)
        .chain([sechs_wochen(tag)])
        .min()
        .unwrap()
}

/// Kennzeichen Midijob of an Entgeltmeldung (Gemeinsames Rundschreiben Meldeverfahren 1.1.6): 1 when
/// every month of the period lay in the Übergangsbereich, 2 when some did; a change out of the
/// Übergangsbereich needs no Ab- and Anmeldung (case lohn-meld-007).
pub fn kennzeichen_midijob(midi: u32, voll: u32) -> Option<&'static str> {
    match (midi, voll) {
        (0, _) => None,
        (_, 0) => Some("1"),
        _ => Some("2"),
    }
}

/// Whether a person gets a UV-Jahresmeldung: everyone with a duty to report to the
/// Sozialversicherung; a Geschäftsführer without it only when recorded as insured in the
/// Unfallversicherung as a Beschäftigter; None: not recorded, asked (case lohn-meld-008).
pub fn uv_jahresmeldung(meldepflichtig: bool, s: &Stand) -> Option<bool> {
    let gf_ohne_sv = s.art == crate::monat::Art::Geschaeftsfuehrer && s.sv.beschaeftigter == Some(false);
    if meldepflichtig {
        Some(true)
    } else if gf_ohne_sv {
        s.uv_versichert
    } else {
        Some(false)
    }
}

/// The Arbeitsentgelt of the UV-Jahresmeldung, up to the Höchstjahresarbeitsverdienst of the
/// insurer (§ 153 Abs. 2 SGB VII; its Satzung). The run settles no contribution-free pay, so the
/// gross pay is the Arbeitsentgelt.
// ponytail: the yearly maximum is not prorated for a part of the year; add when the kb states it.
pub fn uv_entgelt(arbeitsentgelt: Decimal, hoechstjahresarbeitsverdienst: Decimal) -> Decimal {
    arbeitsentgelt.min(hoechstjahresarbeitsverdienst)
}

/// Six weeks after a day (§§ 6, 8 Abs. 1 DEÜV; kb: 01.01.2026 gives 12.02.2026).
fn sechs_wochen(t: NaiveDate) -> NaiveDate {
    t + Days::new(42)
}

pub(crate) async fn liste(ctx: &mut Ctx, b: Uuid, jahr: i32) -> Result<Vec<SvMeldung>, Error> {
    let laeufe = laeufe(ctx, b, jahr).await?;
    let kalender = fristen::kalender(ctx).await?;
    let mut out = Vec::new();
    let stnr: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
        .fetch_one(ctx.db())
        .await?;
    let sp = ctx.sprache;
    let mut vormonat: Option<(NaiveDate, &Value)> = None;
    for (m, e, _) in &laeufe {
        let w = crate::befehle::werte(ctx, crate::befehle::monatsende(*m)).await?;
        let vorher = vormonat
            .filter(|(v, _)| *v + chrono::Months::new(1) == *m)
            .map(|(_, v)| &v["beitragsnachweise"]);
        vormonat = Some((*m, e));
        for (key, felder) in e["beitragsnachweise"].as_object().into_iter().flatten() {
            // A fixed salary gives the same amounts every month: the Dauer-Beitragsnachweis
            // (Kennzeichen 1) is proposed; a month that differs is pointed out (kb
            // meldungen-zur-sozialversicherung.md, "Folgen für die Software").
            let gleich = vorher.map(|v| &v[key] == felder);
            let dauer = match gleich {
                Some(true) => Some(sp.pick(
                    "The amounts equal the previous month: with a fixed salary a Dauer-Beitragsnachweis (Kennzeichen 1) can be considered, where the portal offers it.",
                    "Die Beträge sind gleich wie im Vormonat: Bei festem Gehalt kommt ein Dauer-Beitragsnachweis (Kennzeichen 1) in Frage, wo das Portal ihn anbietet.",
                )),
                Some(false) => Some(sp.pick(
                    "The amounts differ from the previous month: a Dauer-Beitragsnachweis given before does not fit this month.",
                    "Die Beträge weichen vom Vormonat ab: Ein früher abgegebener Dauer-Beitragsnachweis passt für diesen Monat nicht.",
                )),
                None => None,
            };
            let st = einzugsstelle(ctx, key, &w, crate::befehle::monatsende(*m), false).await?;
            let (name, sitz) = (st.name, st.sitz);
            let minijob = key == "Minijob-Zentrale";
            let mut f = vec![
                feld("Einzugsstelle", Some(name.clone())),
                feld("Betriebsnummer der Einzugsstelle", (!minijob).then(|| key.clone())),
                feld("Zeitraum", Some(m.format("%m.%Y").to_string())),
            ];
            for x in felder.as_array().into_iter().flatten() {
                f.push(feld(x[0].as_str().unwrap_or_default(), Some(euro(d(&x[1])))));
            }
            if minijob {
                f.push(feld("Steuernummer des Arbeitgebers", stnr.clone()));
            }
            // Beitragsschätzung (§ 23 Abs. 1 SGB IV, § 9 Abs. 1 Nr. 10 BVV; kb sozialversicherung-
            // beitraege.md): what is reported is the voraussichtliche Höhe plus the Restbeitrag of the
            // previous month.
            if let Some(z) = crate::schaetzung::berechnen(ctx, b, *m)
                .await?
                .lines
                .into_iter()
                .find(|z| &z.einzugsstelle == key)
                && let Some(est) = z.estimate
            {
                f.push(feld("Voraussichtliche Beiträge", Some(euro(est))));
                f.push(feld("Restbeitrag Vormonat", Some(euro(z.restbeitrag_previous_month))));
                f.push(feld("Summe", Some(euro(est + z.restbeitrag_previous_month))));
            }
            out.push(SvMeldung {
                schluessel: format!("bn-{}-{key}", m.format("%Y-%m")),
                art: SvArt::Beitragsnachweis,
                titel: format!("Beitragsnachweis {}", Sprache::De.monat(*m)),
                formular: if minijob {
                    "Beitragsnachweis geringfügig Beschäftigte"
                } else {
                    "Beitragsnachweis (Allgemein, Knappschaft, See)"
                }
                .into(),
                empfaenger: name,
                frist: sitz.and_then(|l| {
                    fristen::sv_termine(*m, &kalender, l)
                        .ok()
                        .map(|t| t.beitragsnachweis_bis)
                }),
                norm: "§ 28f Abs. 3 SGB IV".into(),
                felder: f,
                rueckfrage: dauer.map(String::from),
                vermerk: None,
            });
        }
    }
    // Persons: start, end, turn of the year and every change of Einzugsstelle, Beitragsgruppe,
    // Personengruppe or across the Geringfügigkeitsgrenze, for everyone with a duty to report
    // (§ 28a SGB IV, §§ 6, 8, 10, 12 DEÜV); a Geschäftsführer without Sozialversicherungspflicht
    // yields none.
    let personen: Vec<(Uuid, i32, String)> = sqlx::query_as(
        "select id, personalnummer, name from arbeitnehmer where betrieb_id = $1 order by personalnummer",
    )
    .bind(b)
    .fetch_all(ctx.db())
    .await?;
    let sp = ctx.sprache;
    let jan = NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap();
    let dez = NaiveDate::from_ymd_opt(jahr, 12, 31).unwrap();
    let e_dez = einstellungen(ctx, b, dez).await?;
    let bnr = e_dez.as_ref().and_then(|e| e.betriebsnummer.clone());
    let uv_nr = e_dez.as_ref().and_then(|e| e.uv_unternehmensnummer.clone());
    let uv_hjav = e_dez.as_ref().and_then(|e| e.uv_hoechstjahresarbeitsverdienst);
    let sofort = e_dez.as_ref().is_some_and(|e| e.sofortmeldung_branch == Some(true));
    let dezember_lauf = laeufe.iter().any(|(m, _, _)| m.month() == 12);
    let mut brutto_betrieb = Decimal::ZERO;
    let mut uv_personen = 0;
    for (id, nr, name) in personen {
        let staende = crate::befehle::staende(ctx, id).await?;
        let Some((_, letzter)) = staende.last() else { continue };
        let s = letzter.clone();
        let mut brutto_person = Decimal::ZERO;
        for (_, e, _) in &laeufe {
            if let Some(a) = abrechnung(e, nr) {
                brutto_person += d(&a["brutto"]);
            }
        }
        let teile = abschnitte(&staende);
        if !teile.is_empty() {
            let kassen = kassennamen(ctx, &teile).await?;
            let portal = None;
            let kopf = |grund: Option<&str>, t: &Abschnitt, gruppe: &Option<String>| {
                vec![
                    feld("Abgabegrund", grund.map(String::from)),
                    feld("Name, Vorname", Some(name.clone())),
                    feld("Versicherungsnummer", portal.clone()),
                    feld("Geburtsdatum", s.geburtsdatum.map(tag)),
                    feld("Betriebsnummer des Beschäftigungsbetriebs", bnr.clone()),
                    feld(
                        "Einzugsstelle",
                        Some(kassen.get(&t.einzugsstelle).cloned().unwrap_or_default()),
                    ),
                    SvFeld {
                        feld: "Personengruppe".into(),
                        wert: Some(t.personengruppe.clone().unwrap_or_else(|| "101".into())),
                        vorschlag: t.personengruppe.is_none(),
                    },
                    feld("Beitragsgruppe", gruppe.clone().or(Some(t.beitragsgruppe.clone()))),
                    feld("Tätigkeitsschlüssel", portal.clone()),
                ]
            };
            let pgr_frage = sp.pick(
            "Personengruppe 101 applies only when no other group fits (for example Auszubildende, Werkstudenten, Altersrentner, Altersteilzeit): confirm it or enter the right one in the person's master data.",
            "Personengruppe 101 gilt nur, wenn keine andere Gruppe passt (zum Beispiel Auszubildende, Werkstudenten, Altersrentner, Altersteilzeit): bestätige sie oder trag die richtige in den Stammdaten der Person ein.",
        );
            for (i, t) in teile.iter().enumerate() {
                // The keys and the pay as the runs of the segment settled them: the Entgelt subject to
                // pension insurance (capped by the run; a Minijob's pay when pension contributions were
                // paid on it; in the Übergangsbereich the reduced Einnahme).
                let mut gruppe = None;
                let (mut rv, mut kv, mut pv, mut av, mut rente) = (
                    Decimal::ZERO,
                    Decimal::ZERO,
                    Decimal::ZERO,
                    Decimal::ZERO,
                    Decimal::ZERO,
                );
                let (mut midi, mut voll) = (0, 0);
                let mut dezember = false;
                for (m, e, _) in &laeufe {
                    let ende = crate::befehle::monatsende(*m);
                    if ende < t.von || t.bis.is_some_and(|b| ende > b) {
                        continue;
                    }
                    let Some(a) = abrechnung(e, nr) else { continue };
                    gruppe = a["beitraege"]["beitragsgruppe"].as_str().map(String::from).or(gruppe);
                    if a["minijob"].is_object() {
                        if d(&a["minijob"]["rentenversicherung_gesamt"]) > Decimal::ZERO {
                            rv += d(&a["brutto"]);
                        }
                    } else {
                        rv += zweig(a, "bemessungsgrundlage", &["Rentenversicherung"]);
                    }
                    if a["uebergangsbereich"].is_object() {
                        midi += 1;
                    } else {
                        voll += 1;
                    }
                    rente += d(&a["brutto"]);
                    kv += zweig(a, "bemessungsgrundlage", &["Krankenversicherung"]);
                    pv += zweig(a, "bemessungsgrundlage", &["Pflegeversicherung"]);
                    av += zweig(a, "bemessungsgrundlage", &["Arbeitslosenversicherung"]);
                    dezember |= m.month() == 12;
                }
                let mut meldungen = personenmeldungen(jahr, t.von, t.bis, dezember);
                if i > 0 {
                    // Started by a change: no Anmeldung of a new employment (10).
                    meldungen.retain(|m| m.art != SvArt::Anmeldung);
                    if (jan..=dez).contains(&t.von)
                        && let Some(w) = t.anfang
                    {
                        meldungen.insert(
                            0,
                            Personenmeldung {
                                art: SvArt::Anmeldung,
                                grund: w.grund(true).unwrap_or(""),
                                von: t.von,
                                bis: None,
                                frist: sechs_wochen(t.von),
                            },
                        );
                    }
                }
                for pm in meldungen {
                    let wechsel = match pm.art {
                        SvArt::Anmeldung if i > 0 => t.anfang,
                        SvArt::Abmeldung => t.folge,
                        _ => None,
                    };
                    // A change (§ 8 Abs. 3, § 12 Abs. 1 and 4 DEÜV): an Ab- and an Anmeldung within the Frist
                    // of § 6, with the first following payroll run, at the latest six weeks after the change
                    // (for the exemption of a Minijob: after the application reached the employer).
                    let (grund, frist, norm) = match wechsel {
                        None => (Some(pm.grund), Some(pm.frist), pm.norm()),
                        Some(w) => {
                            let neu = if pm.art == SvArt::Abmeldung {
                                teile.get(i + 1)
                            } else {
                                Some(t)
                            };
                            let tag = neu.and_then(|n| n.meldetag).or(if pm.art == SvArt::Abmeldung {
                                pm.bis.map(|b| b + Days::new(1))
                            } else {
                                Some(pm.von)
                            });
                            (
                                w.grund(pm.art == SvArt::Anmeldung),
                                tag.map(|x| aenderung_frist(x, &laeufe)),
                                if w == Wechsel::Geringfuegigkeit {
                                    "§ 28a Abs. 1 Nr. 18 SGB IV, § 8 Abs. 3 DEÜV"
                                } else {
                                    "§ 28a Abs. 1 SGB IV, § 12 Abs. 1 und 4 DEÜV"
                                },
                            )
                        }
                    };
                    let mut f = kopf(grund, t, &gruppe);
                    let mut fragen: Vec<&str> = vec![];
                    if t.personengruppe.is_none() {
                        fragen.push(pgr_frage);
                    }
                    if wechsel.is_some() {
                        fragen.push(sp.pick(
                        "A change in the employment: an Abmeldung and an Anmeldung are due with the next payroll run, at the latest six weeks after the change. Choose the Abgabegrund in the portal where none is shown.",
                        "Eine Änderung im Beschäftigungsverhältnis: eine Abmeldung und eine Anmeldung sind mit der nächsten Lohnabrechnung abzugeben, spätestens sechs Wochen nach der Änderung. Wähle den Abgabegrund im Portal, wo keiner steht.",
                    ));
                    }
                    let (schluessel, titel) = match pm.art {
                        SvArt::Anmeldung => {
                            f.push(feld("Beginn der Beschäftigung", Some(tag(pm.von))));
                            f.push(feld("Anschrift", None));
                            f.push(feld("Staatsangehörigkeit", None));
                            if i == 0 {
                                (format!("an-{id}"), format!("Anmeldung {name}"))
                            } else {
                                (
                                    format!("an-{id}-{}", pm.von),
                                    format!("Anmeldung {name} ab {}", tag(pm.von)),
                                )
                            }
                        }
                        art => {
                            let von = pm.von;
                            f.push(feld(
                                "Zeitraum",
                                Some(format!("{} bis {}", tag(von), tag(pm.bis.unwrap_or(von)))),
                            ));
                            f.push(feld(
                                "Beitragspflichtiges Arbeitsentgelt",
                                meldung_entgelt(rv).map(|x| x.to_string()),
                            ));
                            if midi > 0 {
                                // Gemeinsames Rundschreiben Meldeverfahren, 1.1.6 (kb minijob-und-midijob.md).
                                f.push(feld(
                                    "Kennzeichen Midijob",
                                    kennzeichen_midijob(midi, voll).map(String::from),
                                ));
                                f.push(feld(
                                    "Entgelt Rentenberechnung",
                                    Some(entgelt_melden(rente).to_string()),
                                ));
                            }
                            if meldung_entgelt(rv).is_none() {
                                for (z, x) in [
                                    ("Krankenversicherung", kv),
                                    ("Pflegeversicherung", pv),
                                    ("Arbeitslosenversicherung", av),
                                ] {
                                    if !x.is_zero() {
                                        f.push(feld(
                                            &format!("Beitragspflichtiges Entgelt {z} im Zeitraum"),
                                            Some(euro(x)),
                                        ));
                                    }
                                }
                                fragen.push(sp.pick(
                                "For a person without pension insurance the Entgelt is not proposed: the Entgelte subject to contributions per branch are shown; enter the value as your Einzugsstelle asks.",
                                "Für eine Person ohne Rentenversicherungspflicht wird das Entgelt nicht vorgeschlagen: die beitragspflichtigen Entgelte je Zweig stehen darunter; trag den Wert nach den Vorgaben deiner Einzugsstelle ein.",
                            ));
                            }
                            match art {
                                SvArt::Abmeldung if t.folge.is_none() => {
                                    (format!("ab-{id}"), format!("Abmeldung {name}"))
                                }
                                SvArt::Abmeldung => (
                                    format!("ab-{id}-{}", pm.bis.unwrap_or(pm.von)),
                                    format!("Abmeldung {name} bis {}", tag(pm.bis.unwrap_or(pm.von))),
                                ),
                                _ => (format!("jm-{jahr}-{id}"), format!("Jahresmeldung {jahr} {name}")),
                            }
                        }
                    };
                    out.push(SvMeldung {
                        schluessel,
                        art: pm.art,
                        titel,
                        formular: "SV-Meldungen (Allgemein, Knappschaft, See)".into(),
                        empfaenger: kassen.get(&t.einzugsstelle).cloned().unwrap_or_default(),
                        frist,
                        norm: norm.into(),
                        felder: f,
                        rueckfrage: (!fragen.is_empty()).then(|| fragen.join(" ")),
                        vermerk: None,
                    });
                }
            }
            // Sofortmeldung (§ 28a Abs. 4 SGB IV, § 7 DEÜV): in a branch with the duty, at the latest when
            // the employment starts; it does not replace the Anmeldung.
            if sofort && (jan..=dez).contains(&teile[0].von) {
                out.push(SvMeldung {
                schluessel: format!("so-{id}"),
                art: SvArt::Sofortmeldung,
                titel: format!("Sofortmeldung {name}"),
                formular: "SV-Meldungen (Allgemein, Knappschaft, See)".into(),
                empfaenger: "Datenstelle der Rentenversicherung".into(),
                frist: Some(teile[0].von),
                norm: "§ 28a Abs. 4 SGB IV, § 7 DEÜV".into(),
                felder: vec![
                    feld("Abgabegrund", Some("20".into())),
                    feld("Name, Vorname", Some(name.clone())),
                    feld("Versicherungsnummer", None),
                    feld("Geburtsdatum", s.geburtsdatum.map(tag)),
                    feld("Betriebsnummer des Arbeitgebers", bnr.clone()),
                    feld("Tag der Beschäftigungsaufnahme", Some(tag(teile[0].von))),
                ],
                rueckfrage: Some(
                    sp.pick(
                        "Without a Versicherungsnummer the report names the day and place of birth and the address.",
                        "Ohne Versicherungsnummer nennt die Meldung Tag und Ort der Geburt und die Anschrift.",
                    )
                    .into(),
                ),
                vermerk: None,
            });
            }
            // Exemption of a Minijob from the pension insurance (§ 6 Abs. 1b and 4 SGB VI): reported with
            // the first following run, at the latest six weeks after the application reached the employer.
            if let Some(eingang) = staende
                .iter()
                .filter(|(_, x)| x.art == crate::monat::Art::Minijob && x.von_rv_befreit)
                .find_map(|(_, x)| x.rv_exemption_received_on)
                .filter(|e| (jan..=dez).contains(e))
                // After the start the exemption is a change of the Beitragsgruppe (Ab- and Anmeldung 32/12).
                .filter(|e| e.with_day(1).unwrap() <= teile[0].von)
            {
                out.push(SvMeldung {
                schluessel: format!("rvb-{id}"),
                art: SvArt::RvExemption,
                titel: format!("Befreiung von der Rentenversicherungspflicht {name}"),
                formular: "SV-Meldungen (Allgemein, Knappschaft, See)".into(),
                empfaenger: "Minijob-Zentrale".into(),
                frist: Some(sechs_wochen(eingang)),
                norm: "§ 6 Abs. 1b und 4 SGB VI, § 28a Abs. 1 Nr. 11 SGB IV".into(),
                felder: vec![
                    feld("Abgabegrund", None),
                    feld("Name, Vorname", Some(name.clone())),
                    feld("Versicherungsnummer", None),
                    feld("Betriebsnummer des Beschäftigungsbetriebs", bnr.clone()),
                    feld("Eingang des Befreiungsantrags", Some(tag(eingang))),
                    feld("Befreit ab", Some(tag(eingang.with_day(1).unwrap()))),
                    feld("Beitragsgruppe", Some(crate::minijob::beitragsgruppe(true, true))),
                ],
                rueckfrage: Some(sp.pick(
                    "The exemption applies from the month the application reached you when it is reported within six weeks and the Minijob-Zentrale does not object within a month; choose the kind of report in the portal.",
                    "Die Befreiung gilt ab dem Monat, in dem dir der Antrag zuging, wenn sie innerhalb von sechs Wochen gemeldet wird und die Minijob-Zentrale nicht innerhalb eines Monats widerspricht; die Art der Meldung wählst du im Portal.",
                ).into()),
                vermerk: None,
            });
            }
        }
        // UV-Jahresmeldung (§ 28a Abs. 2a SGB IV; kb meldungen-zur-sozialversicherung.md,
        // "Unfallversicherung"): every person insured in the Unfallversicherung as a Beschäftigter
        // who was paid in the year, once the year is settled; a Geschäftsführer without SV duty only
        // when recorded as insured, else asked. The Arbeitsentgelt up to the insurer's
        // Höchstjahresarbeitsverdienst when it is entered; the Gefahrtarifstelle in the portal.
        let uv = uv_jahresmeldung(!teile.is_empty(), &s);
        if uv != Some(false) && brutto_person > Decimal::ZERO && (dezember_lauf || s.ende.is_some_and(|e| e <= dez)) {
            let von = staende[0].1.beginn.max(jan);
            if uv.is_none() {
                out.push(SvMeldung {
                    schluessel: format!("uv-{jahr}-{id}"),
                    art: SvArt::UvJahresmeldung,
                    titel: format!("UV-Jahresmeldung {jahr} {name}"),
                    formular: "UV-Jahresmeldung (an Deutsche Rentenversicherung)".into(),
                    empfaenger: "Deutsche Rentenversicherung".into(),
                    frist: None,
                    norm: "§ 28a Abs. 2a SGB IV, § 2 Abs. 1 Nr. 1 SGB VII".into(),
                    felder: vec![feld("Name, Vorname", Some(name.clone()))],
                    rueckfrage: Some(sp.pick(
                        "Whether this Geschäftsführer is insured in the Unfallversicherung as a Beschäftigter depends on your case: ask the Unfallversicherungsträger and record the answer in the person's data (uv_versichert). Insured only as Unternehmer or voluntarily: no UV-Jahresmeldung.",
                        "Ob dieser Geschäftsführer als Beschäftigter in der Unfallversicherung versichert ist, hängt von deinem Fall ab: frag den Unfallversicherungsträger und trag die Antwort bei der Person ein. Nur als Unternehmer oder freiwillig versichert: keine UV-Jahresmeldung.",
                    ).into()),
                    vermerk: None,
                });
                continue;
            }
            uv_personen += 1;
            brutto_betrieb += brutto_person;
            let bis = s.ende.filter(|e| *e <= dez).unwrap_or(dez);
            out.push(SvMeldung {
                schluessel: format!("uv-{jahr}-{id}"),
                art: SvArt::UvJahresmeldung,
                titel: format!("UV-Jahresmeldung {jahr} {name}"),
                formular: "UV-Jahresmeldung (an Deutsche Rentenversicherung)".into(),
                empfaenger: "Deutsche Rentenversicherung".into(),
                frist: Some(uv_frist(jahr)),
                norm: "§ 28a Abs. 2a SGB IV".into(),
                felder: vec![
                    feld("Abgabegrund", Some("92".into())),
                    feld("Name, Vorname", Some(name.clone())),
                    feld("Versicherungsnummer", None),
                    feld("Betriebsnummer des Beschäftigungsbetriebs", bnr.clone()),
                    feld("Zeitraum", Some(format!("{} bis {}", tag(von), tag(bis)))),
                    feld("Unternehmernummer", uv_nr.clone()),
                    feld("Betriebsnummer des Unfallversicherungsträgers", None),
                    feld(
                        "Beitragspflichtiges Arbeitsentgelt in der Unfallversicherung",
                        uv_hjav.map(|h| euro(uv_entgelt(brutto_person, h))),
                    ),
                    feld("Gefahrtarifstelle", None),
                    feld("Bruttoarbeitsentgelt laut Lohnkonto", Some(euro(brutto_person))),
                ],
                rueckfrage: None,
                vermerk: None,
            });
        }
    }
    // Lohnnachweis zur Unfallversicherung (§ 99 Abs. 1 SGB IV): once per year of the Betrieb.
    if uv_personen > 0 {
        out.push(SvMeldung {
            schluessel: format!("ln-{jahr}"),
            art: SvArt::Lohnnachweis,
            titel: format!("Lohnnachweis zur Unfallversicherung {jahr}"),
            formular: "UV-Lohnnachweis (an BG oder Unfallkasse)".into(),
            empfaenger: "Unfallversicherungsträger".into(),
            frist: Some(uv_frist(jahr)),
            norm: "§ 99 Abs. 1 SGB IV".into(),
            felder: vec![
                feld("Unternehmensnummer", uv_nr.clone()),
                feld("Betriebsnummer des Unfallversicherungsträgers", None),
                feld("PIN", None),
                feld("Arbeitsentgelt je Gefahrtarifstelle", None),
                feld("Arbeitsstunden je Gefahrtarifstelle", None),
                feld("Zahl der Versicherten", Some(uv_personen.to_string())),
                feld("Bruttoarbeitsentgelt laut Lohnkonten", Some(euro(brutto_betrieb))),
            ],
            rueckfrage: Some(sp.pick(
                "The portal retrieves the data of your assessment with the access data of your Unfallversicherungsträger; enter the Entgelt and the hours per Gefahrtarifstelle there.",
                "Das Portal ruft mit den Zugangsdaten deines Unfallversicherungsträgers die Veranlagungsdaten ab; trag dort Entgelt und Arbeitsstunden je Gefahrtarifstelle ein.",
            ).into()),
            vermerk: None,
        });
    }
    let vermerke: Vec<(Uuid, String, NaiveDate)> = sqlx::query_as(
        "select id, schluessel, am from sv_meldung_vermerk where betrieb_id = $1 and zurueckgenommen_am is null",
    )
    .bind(b)
    .fetch_all(ctx.db())
    .await?;
    for x in &mut out {
        x.vermerk = vermerke.iter().find(|v| v.1 == x.schluessel).map(|v| Vermerk {
            vermerk_id: v.0,
            am: v.2,
        });
    }
    out.sort_by_key(|x| x.frist);
    Ok(out)
}

pub struct SvListe;

impl Command for SvListe {
    const NAME: &'static str = "sv_meldung.list";
    const DESCRIPTION: &'static str = "The reports to the Sozialversicherung of a calendar year, prepared for the person to type into the SV-Meldeportal: Beitragsnachweis per Einzugsstelle and settled month, Anmeldung, Abmeldung and Jahresmeldung per person, each with the portal form, its Frist, the values in the order of the statutory content (null: entered in the portal) and whether the person recorded it as sent. The product transmits nothing and fills no portal.";
    const KIND: Kind = Kind::Query;
    type Payload = SvListePayload;
    type Output = SvMeldungen;
    async fn handle(p: SvListePayload, ctx: &mut Ctx) -> Result<SvMeldungen, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        Ok(SvMeldungen {
            jahr: p.jahr,
            meldungen: liste(ctx, b, p.jahr).await?,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "SvMeldungVermerkenPayload")]
pub struct SvVermerkenPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "year")]
    pub jahr: i32,
    pub schluessel: String,
    /// The day the person sent the report in the portal.
    pub am: NaiveDate,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "SvMeldungVermerkt")]
pub struct SvVermerkt {
    pub vermerk_id: Uuid,
}

pub struct SvVermerken;

impl Command for SvVermerken {
    const NAME: &'static str = "sv_meldung.record";
    const DESCRIPTION: &'static str = "Record that a person typed a prepared report into the SV-Meldeportal and sent it, with the day. Only a person: the portal may be filled by hand only, and no program or agent operates it.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    type Payload = SvVermerkenPayload;
    type Output = SvVermerkt;
    async fn handle(p: SvVermerkenPayload, ctx: &mut Ctx) -> Result<SvVermerkt, Error> {
        let b = betrieb(ctx, p.betrieb_id).await?;
        let m = liste(ctx, b, p.jahr)
            .await?
            .into_iter()
            .find(|m| m.schluessel == p.schluessel);
        let m = m.ok_or_else(|| {
            Error::new(
                Code::NotFound,
                format!("no prepared report {} in {}", p.schluessel, p.jahr),
            )
            .de(format!(
                "Eine vorbereitete Meldung {} gibt es in {} nicht.",
                p.schluessel, p.jahr
            ))
        })?;
        if m.vermerk.is_some() {
            return Err(Error::new(Code::Conflict, "this report is recorded as sent already")
                .de("Diese Meldung ist schon als abgegeben vermerkt."));
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into sv_meldung_vermerk (mandant_id, id, betrieb_id, schluessel, am, angelegt_am) values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(b)
        .bind(&p.schluessel)
        .bind(p.am)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        if m.art == SvArt::Beitragsnachweis
            && let Some(f) = m.frist.filter(|f| p.am > *f)
        {
            ctx.warn(
                "beitragsnachweis_frist_past",
                &format!("The Beitragsnachweis was due by {f}; without it the Einzugsstelle may estimate the pay (§ 28f Abs. 3 SGB IV)."),
                &format!(
                    "Der Beitragsnachweis war bis {} fällig; fehlt er, kann die Einzugsstelle das Arbeitsentgelt schätzen (§ 28f Abs. 3 SGB IV).",
                    tag(f)
                ),
            );
        }
        Ok(SvVermerkt { vermerk_id: id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "SvMeldungZuruecknehmenPayload")]
pub struct SvZuruecknehmenPayload {
    pub vermerk_id: Uuid,
}

pub struct SvZuruecknehmen;

impl Command for SvZuruecknehmen {
    const NAME: &'static str = "sv_meldung.roll_back";
    const DESCRIPTION: &'static str =
        "Take back the record that a report was sent in the SV-Meldeportal; the report is open again.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = SvZuruecknehmenPayload;
    type Output = crate::befehle::Ok_;
    async fn handle(p: SvZuruecknehmenPayload, ctx: &mut Ctx) -> Result<crate::befehle::Ok_, Error> {
        let n = sqlx::query(
            "update sv_meldung_vermerk set zurueckgenommen_am = $2 where id = $1 and zurueckgenommen_am is null",
        )
        .bind(p.vermerk_id)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?
        .rows_affected();
        if n == 0 {
            return Err(Error::new(Code::NotFound, "no such record").de("Diesen Vermerk gibt es nicht."));
        }
        Ok(crate::befehle::Ok_ { ok: true })
    }
}
