//! Prepared values a person types into an official portal (#133 blocks 7 and 8): the
//! Lohnsteuerbescheinigung per person and year by the numbers of the Muster 2026 (kb
//! lohn/lohnsteuer-anmeldung-und-bescheinigungen.md, "Lohnsteuerbescheinigung"), and the reports
//! for the SV-Meldeportal (kb lohn/meldungen-zur-sozialversicherung.md): Beitragsnachweis per
//! Einzugsstelle and month, Anmeldung, Abmeldung, Jahresmeldung. The product transmits none of them
//! and feeds no portal; `sv_meldung.vermerken` records that the person did.

use chrono::{Datelike, Days, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::Uuid;
use decuma_mandant::fristen;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::befehle::{Stand, betrieb, internal};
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

// ---------- lohnsteuerbescheinigung.lesen ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "LohnsteuerbescheinigungPayload")]
pub struct LsbPayload {
    pub arbeitnehmer_id: Uuid,
    pub jahr: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "LohnsteuerbescheinigungZeile")]
pub struct LsbZeile {
    /// The number of the official Muster.
    pub nr: String,
    pub bezeichnung: String,
    /// None: the person enters it from `bestandteile` (see `rueckfrage`).
    pub betrag: Option<Decimal>,
    pub bestandteile: Vec<(String, Decimal)>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Lohnsteuerbescheinigung {
    pub arbeitnehmer_id: Uuid,
    pub personalnummer: i32,
    pub name: String,
    pub jahr: i32,
    /// Bescheinigungszeitraum (number 1).
    pub von: NaiveDate,
    pub bis: NaiveDate,
    /// The Lohnsteuerabzugsmerkmale of the last Lohnzahlungszeitraum.
    pub merkmale: crate::lohnsteuer::Merkmale,
    pub geburtsdatum: Option<NaiveDate>,
    pub finanzamt: Option<String>,
    pub steuernummer: Option<String>,
    /// Last day of February of the next year, moved past a weekend or holiday (§ 93c Abs. 1 Nr. 1,
    /// § 108 Abs. 3 AO).
    pub frist: NaiveDate,
    pub zeilen: Vec<LsbZeile>,
    /// A neutral question for the numbers shown by their parts.
    pub rueckfrage: Option<String>,
}

pub struct LsbLesen;

impl Command for LsbLesen {
    const NAME: &'static str = "lohnsteuerbescheinigung.lesen";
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
        let (mut brutto, mut lst, mut soli, mut kist) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
        let [mut rv_ag, mut rv_an, mut kv, mut zb, mut pv, mut kl, mut av] = [Decimal::ZERO; 7];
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
            brutto += d(&x["brutto"]);
            lst += d(&x["lohnsteuer"]);
            soli += d(&x["solidaritaetszuschlag"]);
            kist += d(&x["kirchensteuer"]);
            rv_ag += zweig(x, "arbeitgeber", &["Rentenversicherung"]);
            rv_an += zweig(x, "arbeitnehmer", &["Rentenversicherung"]);
            kv += zweig(x, "arbeitnehmer", &["Krankenversicherung"]);
            zb += zweig(x, "arbeitnehmer", &["Zusatzbeitrag"]);
            pv += zweig(x, "arbeitnehmer", &["Pflegeversicherung"]);
            kl += zweig(x, "arbeitnehmer", &["ZuschlagKinderlose"]);
            av += zweig(x, "arbeitnehmer", &["Arbeitslosenversicherung"]);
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
        let z = |nr: &str, bez: &str, betrag: Decimal| LsbZeile {
            nr: nr.into(),
            bezeichnung: bez.into(),
            betrag: Some(betrag),
            bestandteile: vec![],
        };
        let mut zeilen = vec![
            z("3", "Bruttoarbeitslohn einschl. Sachbezüge", brutto),
            z("4", "Einbehaltene Lohnsteuer von 3.", lst),
            z("5", "Einbehaltener Solidaritätszuschlag von 3.", soli),
            z("6", "Einbehaltene Kirchensteuer des Arbeitnehmers von 3.", kist),
        ];
        if !rv_ag.is_zero() {
            zeilen.push(z("22a", "Arbeitgeberanteil zur gesetzlichen Rentenversicherung", rv_ag));
        }
        if !rv_an.is_zero() {
            zeilen.push(z(
                "23a",
                "Arbeitnehmeranteil zur gesetzlichen Rentenversicherung",
                rv_an,
            ));
        }
        let teile = !(kv + zb + pv + kl).is_zero();
        if !(kv + zb).is_zero() {
            zeilen.push(LsbZeile {
                nr: "25".into(),
                bezeichnung: "Arbeitnehmerbeiträge zur gesetzlichen Krankenversicherung".into(),
                betrag: None,
                bestandteile: vec![("allgemeiner Beitrag".into(), kv), ("Zusatzbeitrag".into(), zb)],
            });
        }
        if !(pv + kl).is_zero() {
            zeilen.push(LsbZeile {
                nr: "26".into(),
                bezeichnung: "Arbeitnehmerbeiträge zur sozialen Pflegeversicherung".into(),
                betrag: None,
                bestandteile: vec![("Beitrag".into(), pv), ("Beitragszuschlag für Kinderlose".into(), kl)],
            });
        }
        if !av.is_zero() {
            zeilen.push(z("27", "Arbeitnehmerbeiträge zur Arbeitslosenversicherung", av));
        }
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
                    "Numbers 25 and 26 show their parts apart. Which parts belong into the number depends on your case: enter the number from these parts, and ask the Finanzamt of the Betriebsstätte if in doubt.",
                    "Die Nummern 25 und 26 zeigen ihre Teile getrennt. Welche Teile in die Nummer gehören, hängt von deinem Fall ab: trag die Nummer aus diesen Teilen ein und frag im Zweifel beim Betriebsstättenfinanzamt nach.",
                )
                .into()
            }),
        })
    }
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
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "SvMeldungFeld")]
pub struct SvFeld {
    pub feld: String,
    /// None: the product does not hold it; the person enters it in the portal.
    pub wert: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct SvMeldung {
    /// Stable key: `bn-<YYYY-MM>-<Einzugsstelle>`, `an-<arbeitnehmer_id>`, `ab-<arbeitnehmer_id>`,
    /// `jm-<jahr>-<arbeitnehmer_id>`.
    pub schluessel: String,
    pub art: SvArt,
    pub titel: String,
    /// The form of the SV-Meldeportal.
    pub formular: String,
    pub empfaenger: String,
    pub frist: Option<NaiveDate>,
    pub felder: Vec<SvFeld>,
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
    pub jahr: i32,
    pub meldungen: Vec<SvMeldung>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "SvMeldungListePayload")]
pub struct SvListePayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    pub jahr: i32,
}

fn feld(f: &str, w: Option<String>) -> SvFeld {
    SvFeld {
        feld: f.into(),
        wert: w,
    }
}

/// Six weeks after a day (§§ 6, 8 Abs. 1 DEÜV; kb: 01.01.2026 gives 12.02.2026).
fn sechs_wochen(t: NaiveDate) -> NaiveDate {
    t + Days::new(42)
}

async fn liste(ctx: &mut Ctx, b: Uuid, jahr: i32) -> Result<Vec<SvMeldung>, Error> {
    let laeufe = laeufe(ctx, b, jahr).await?;
    let kalender = fristen::kalender(ctx).await?;
    let mut out = Vec::new();
    let stnr: Option<String> = sqlx::query_scalar("select steuernummer from mandant")
        .fetch_one(ctx.db())
        .await?;
    for (m, e, _) in &laeufe {
        let w = crate::befehle::werte(ctx, crate::befehle::monatsende(*m)).await?;
        for (key, felder) in e["beitragsnachweise"].as_object().into_iter().flatten() {
            let (name, sitz) = einzugsstelle(ctx, key, &w).await?;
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
                felder: f,
                vermerk: None,
            });
        }
    }
    // Persons: start, end and turn of the year, for everyone with a duty to report (§ 28a SGB IV);
    // a Geschäftsführer without Sozialversicherungspflicht yields none.
    let personen: Vec<(Uuid, i32, String, Value)> = sqlx::query_as(
        "select a.id, a.personalnummer, a.name, s.daten from arbeitnehmer a
           join lateral (select daten from arbeitnehmer_stand where arbeitnehmer_id = a.id
                         order by gueltig_ab desc, angelegt_am desc limit 1) s on true
          where a.betrieb_id = $1 order by a.personalnummer",
    )
    .bind(b)
    .fetch_all(ctx.db())
    .await?;
    let jan = NaiveDate::from_ymd_opt(jahr, 1, 1).unwrap();
    let dez = NaiveDate::from_ymd_opt(jahr, 12, 31).unwrap();
    for (id, nr, name, s) in personen {
        let s: Stand = serde_json::from_value(s).map_err(internal)?;
        let minijob = s.art == crate::monat::Art::Minijob;
        let ohne_sv = s.art == crate::monat::Art::Geschaeftsfuehrer && s.sv.beschaeftigter == Some(false);
        let pflichtig = minijob
            || (!ohne_sv
                && (s.sv.krankenversicherung != crate::sv::Krankenversicherung::Keine
                    || s.sv.rentenversicherung
                    || s.sv.arbeitslosenversicherung));
        if !pflichtig {
            continue;
        }
        let empfaenger = match s.krankenkasse_id {
            _ if minijob => "Minijob-Zentrale".to_string(),
            Some(k) => sqlx::query_scalar::<_, String>(
                "select name from krankenkasse where id = $1 order by gueltig_ab desc limit 1",
            )
            .bind(k)
            .fetch_optional(ctx.db())
            .await?
            .unwrap_or_default(),
            None => String::new(),
        };
        // The keys and the pay as the runs settled them.
        let mut gruppe = None;
        let mut pgr = None;
        let mut entgelt = Decimal::ZERO;
        let mut dezember = false;
        for (m, e, _) in &laeufe {
            let Some(a) = abrechnung(e, nr) else { continue };
            gruppe = a["beitraege"]["beitragsgruppe"].as_str().map(String::from).or(gruppe);
            pgr = a["minijob"]["personengruppe"].as_str().map(String::from).or(pgr);
            let rv = zweig(a, "bemessungsgrundlage", &["Rentenversicherung"]);
            entgelt += if rv.is_zero() {
                zweig(a, "bemessungsgrundlage", &["Krankenversicherung"])
            } else {
                rv
            };
            dezember |= m.month() == 12;
        }
        let portal = None;
        let kopf = |grund: &str| {
            vec![
                feld("Abgabegrund", Some(grund.into())),
                feld("Name, Vorname", Some(name.clone())),
                feld("Versicherungsnummer", portal.clone()),
                feld("Geburtsdatum", s.geburtsdatum.map(tag)),
                feld("Betriebsnummer des Beschäftigungsbetriebs", portal.clone()),
                feld("Einzugsstelle", Some(empfaenger.clone())),
                feld("Personengruppe", pgr.clone()),
                feld("Beitragsgruppe", gruppe.clone()),
                feld("Tätigkeitsschlüssel", portal.clone()),
            ]
        };
        let mut neu = |schluessel: String, art, titel: String, frist, felder| {
            out.push(SvMeldung {
                schluessel,
                art,
                titel,
                formular: "SV-Meldungen (Allgemein, Knappschaft, See)".into(),
                empfaenger: empfaenger.clone(),
                frist: Some(frist),
                felder,
                vermerk: None,
            })
        };
        if (jan..=dez).contains(&s.beginn) {
            let mut f = kopf("10");
            f.push(feld("Beginn der Beschäftigung", Some(tag(s.beginn))));
            f.push(feld("Anschrift", None));
            f.push(feld("Staatsangehörigkeit", None));
            neu(
                format!("an-{id}"),
                SvArt::Anmeldung,
                format!("Anmeldung {name}"),
                sechs_wochen(s.beginn),
                f,
            );
        }
        let von = s.beginn.max(jan);
        match s.ende {
            Some(ende) if (jan..=dez).contains(&ende) => {
                let mut f = kopf("30");
                f.push(feld("Zeitraum", Some(format!("{} bis {}", tag(von), tag(ende)))));
                f.push(feld("Beitragspflichtiges Arbeitsentgelt", Some(euro(entgelt))));
                neu(
                    format!("ab-{id}"),
                    SvArt::Abmeldung,
                    format!("Abmeldung {name}"),
                    sechs_wochen(ende),
                    f,
                );
            }
            Some(ende) if ende < dez => {}
            _ if dezember && s.beginn <= dez => {
                let mut f = kopf("50");
                f.push(feld("Zeitraum", Some(format!("{} bis {}", tag(von), tag(dez)))));
                f.push(feld("Beitragspflichtiges Arbeitsentgelt", Some(euro(entgelt))));
                // § 10 DEÜV: at the latest by 15 February of the following year.
                neu(
                    format!("jm-{jahr}-{id}"),
                    SvArt::Jahresmeldung,
                    format!("Jahresmeldung {jahr} {name}"),
                    NaiveDate::from_ymd_opt(jahr + 1, 2, 15).unwrap(),
                    f,
                );
            }
            _ => {}
        }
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
    const NAME: &'static str = "sv_meldung.liste";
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
    const NAME: &'static str = "sv_meldung.vermerken";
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
                "beitragsnachweis_frist_vorbei",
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
    const NAME: &'static str = "sv_meldung.zuruecknehmen";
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
