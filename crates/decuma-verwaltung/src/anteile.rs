//! The Gesellschafter of a Kapitalgesellschaft as master data (Verwaltung 1, block 1; kb
//! verwaltung/gewinnausschuettung-gmbh.md, kb verwaltung/offenlegung-feststellung-
//! transparenzregister.md): name, address, natural person or Kapitalgesellschaft, the nominal
//! Geschäftsanteil from a day, for a natural person the Kirchensteuermerkmal with the day it was
//! obtained and the details the Transparenzregister asks (§ 19 Abs. 1 GwG). Every change is an
//! appended row with its valid-from day (`pflicht_angabe`, key `gesellschafter:<id>`). The
//! Stammkapital is the sum of the Geschäftsanteile, checked against the balance of the Konten of
//! the Gezeichnetes Kapital; a difference is a warning. A change of a share raises the reminder for
//! the Transparenzregister; direct holdings of natural persons above the share of § 3 Abs. 2 GwG are
//! proposed as wirtschaftlich Berechtigte, a holding through a company is flagged and proposes nobody.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ausschuettungen::Kirchensteuermerkmal;
use crate::zahlung::Werte;
use crate::{internal, validation};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Art {
    NatuerlichePerson,
    Kapitalgesellschaft,
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Angaben {
    /// Set to change a Gesellschafter recorded before; absent for a new one.
    #[serde(default)]
    pub id: Option<Uuid>,
    /// The day the values hold from (a change of share: the day of the transfer).
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    pub name: String,
    #[serde(default)]
    #[serde(rename = "postal_address")]
    pub anschrift: String,
    #[serde(rename = "kind")]
    pub art: Art,
    /// The nominal Geschäftsanteil in whole Euro (§ 5 Abs. 2 GmbHG), all shares together; 0 when
    /// the Gesellschafter left. With `shares` it is their sum and may be left out.
    #[serde(default)]
    pub geschaeftsanteil: Betrag,
    /// The numbered Geschäftsanteile of the Gesellschafterliste (§ 40 Abs. 1 GmbHG), each in whole Euro.
    #[serde(default)]
    pub shares: Vec<Share>,
    /// A notary took part in the change: the notary files the new Gesellschafterliste (§ 40 Abs. 2
    /// GmbHG), so no reminder to the Geschäftsführer.
    #[serde(default)]
    pub notary_involved: bool,
    /// Natural person: the Kirchensteuermerkmal as the Bundeszentralamt returned it (None: not
    /// kirchensteuerpflichtig or not obtained yet) and the day it was obtained.
    #[serde(default)]
    pub kirchensteuermerkmal: Option<Kirchensteuermerkmal>,
    #[serde(default)]
    pub kirchensteuermerkmal_am: Option<NaiveDate>,
    /// Natural person, for the Transparenzregister (§ 19 Abs. 1 GwG).
    #[serde(default)]
    #[serde(rename = "date_of_birth")]
    pub geburtsdatum: Option<NaiveDate>,
    #[serde(default)]
    pub wohnort: Option<String>,
    #[serde(default)]
    pub staatsangehoerigkeiten: Vec<String>,
}

/// One numbered Geschäftsanteil.
#[derive(Clone, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "Geschaeftsanteil")]
#[serde(deny_unknown_fields)]
pub struct Share {
    /// The laufende Nummer in the Gesellschafterliste.
    pub number: u32,
    /// The Nennbetrag in whole Euro.
    pub nominal: Betrag,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "GesellschafterStand")]
pub struct Eintrag {
    pub id: Uuid,
    #[serde(flatten)]
    pub angaben: Angaben,
    /// Share of the Stammkapital in percent (two decimals), all shares together.
    #[serde(rename = "percent")]
    pub prozent: Betrag,
    /// The percent of each numbered share, in the order of `shares` (§ 40 Abs. 1 Satz 1 GmbHG).
    pub share_percent: Vec<Betrag>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Transparenz {
    /// The proposal for the person to confirm: natural persons holding directly more than the
    /// share of § 3 Abs. 2 GwG, or the Geschäftsführer as fictitious ones (`fictitious`).
    pub wirtschaftlich_berechtigte: Vec<String>,
    /// A Gesellschafter is a company: who stands behind it is not derived; asked instead.
    pub mittelbar: bool,
    /// The proposal is the Geschäftsführer (§ 3 Abs. 2 Satz 5 GwG): nobody holds more than the share
    /// and no company is involved.
    pub fictitious: bool,
    /// Set after a change of the Gesellschafter without a notary until the day the new
    /// Gesellschafterliste was filed is recorded (gesellschafterliste.record_filed): the
    /// Geschäftsführer file it (§ 40 Abs. 1 GmbHG).
    pub gesellschafterliste: Option<String>,
    /// The day the Geschäftsführer last filed the Gesellschafterliste, as recorded.
    pub gesellschafterliste_filed_on: Option<NaiveDate>,
    /// The day of the last notification filed (an Einreichung of kind registermitteilung).
    pub letzte_mitteilung: Option<NaiveDate>,
    /// Set while a change of the Gesellschafter is newer than the last notification.
    pub erinnerung: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "Anteilsstand")]
pub struct Stand {
    pub am: NaiveDate,
    pub gesellschafter: Vec<Eintrag>,
    /// The Stammkapital of the Gesellschaftsvertrag (gesellschaftsvertrag.record), else the sum of
    /// the Geschäftsanteile.
    pub stammkapital: Betrag,
    /// The sum of the Nennbeträge of all Geschäftsanteile.
    pub sum_of_shares: Betrag,
    /// Warning stammkapital_weicht_ab is open: a distribution is not split onto the Gesellschafter.
    pub stammkapital_weicht_ab: bool,
    /// The other key of distribution the Gesellschaftsvertrag sets, if recorded (§ 29 Abs. 3 Satz 2 GmbHG).
    pub verteilungsmassstab: Option<String>,
    /// The balance of the Konten of the Gezeichnetes Kapital on the day (Haben minus Soll), without
    /// erworbene eigene Anteile and nicht eingeforderte ausstehende Einlagen.
    pub kontosaldo: Betrag,
    /// The balance of the Konto of erworbene eigene Anteile (SKR04 2909, SKR03 0819; Soll minus
    /// Haben): not 0 opens the warning eigene_anteile, and a distribution is not split.
    pub eigene_anteile: Betrag,
    pub transparenzregister: Transparenz,
}

/// All rows (id, Angaben, recorded at) in the order they were written.
async fn zeilen(ctx: &mut Ctx) -> Result<Vec<(Uuid, Angaben, chrono::DateTime<chrono::Utc>)>, Error> {
    let rows: Vec<(String, Option<Value>, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        "select schluessel, wert, am from pflicht_angabe where schluessel like 'gesellschafter:%' order by nr",
    )
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(k, w, am)| {
            let id = k.strip_prefix("gesellschafter:")?.parse().ok()?;
            Some((id, serde_json::from_value(w?).ok()?, am))
        })
        .collect())
}

/// The Kirchensteuermerkmal a computation reads for each Gesellschafter (by name): the one of the
/// newest record, which holds the latest answer of the Bundeszentralamt (None: a Nullwert or not
/// kirchensteuerpflichtig). An earlier Merkmal stays in the records as archive for the audit and the
/// retention export and is read by no computation, not even for a Zufluss of an earlier year (kb
/// verwaltung/gewinnausschuettung-gmbh.md, "Kirchensteuer"; case vw-aus-018).
/// Every name a Gesellschafter's records carried maps to it.
pub fn operative_merkmale(rows: &[(Uuid, Angaben)]) -> BTreeMap<String, Option<Kirchensteuermerkmal>> {
    let mut neu: BTreeMap<Uuid, &Angaben> = BTreeMap::new();
    for (id, a) in rows {
        neu.insert(*id, a);
    }
    rows.iter()
        .map(|(id, a)| (a.name.clone(), neu[id].kirchensteuermerkmal.clone()))
        .collect()
}

/// `operative_merkmale` of the stored records.
pub async fn merkmale(ctx: &mut Ctx) -> Result<BTreeMap<String, Option<Kirchensteuermerkmal>>, Error> {
    let rows: Vec<(Uuid, Angaben)> = zeilen(ctx).await?.into_iter().map(|(i, a, _)| (i, a)).collect();
    Ok(operative_merkmale(&rows))
}

/// The Gesellschafter holding a share on `am`: per id the newest row valid on that day.
pub fn am_tag(rows: &[(Uuid, Angaben)], am: NaiveDate) -> Vec<(Uuid, Angaben)> {
    let mut je: BTreeMap<Uuid, &Angaben> = BTreeMap::new();
    for (id, a) in rows.iter().filter(|(_, a)| a.gueltig_ab <= am) {
        if je.get(id).is_none_or(|x| x.gueltig_ab <= a.gueltig_ab) {
            je.insert(*id, a);
        }
    }
    let mut v: Vec<(Uuid, Angaben)> = je
        .into_iter()
        .filter(|(_, a)| a.geschaeftsanteil > Betrag::ZERO)
        .map(|(id, a)| (id, a.clone()))
        .collect();
    v.sort_by(|a, b| {
        b.1.geschaeftsanteil
            .cmp(&a.1.geschaeftsanteil)
            .then(a.1.name.cmp(&b.1.name))
    });
    v
}

/// The refusals of Geschäftsanteile (kb verwaltung/gesellschafter-stammdaten.md, "Folgen für die
/// Software"): a Nennbetrag with cents (§ 5 Abs. 2 Satz 1 GmbHG), the Stammkapital of a GmbH below
/// the least amount (§ 5 Abs. 1, § 5a Abs. 1 GmbHG; rule data `verwaltung gesellschafter`).
pub fn pruefen(w: &Werte, ug: bool, stammkapital: Option<Betrag>, nennbetraege: &[Betrag]) -> Result<(), Error> {
    if nennbetraege.iter().any(|n| *n < Betrag::ZERO || !n.fract().is_zero()) {
        return Err(validation(
            "a Nennbetrag is in whole Euro (§ 5 Abs. 2 GmbHG)",
            "Ein Nennbetrag lautet auf volle Euro (§ 5 Abs. 2 GmbHG).",
        ));
    }
    let min = w.betrag("mindeststammkapital_gmbh");
    if let Some(k) = stammkapital {
        if k <= Betrag::ZERO || !k.fract().is_zero() {
            return Err(validation(
                "the Stammkapital is a positive amount in whole Euro",
                "Das Stammkapital ist ein positiver Betrag in vollen Euro.",
            ));
        }
        if !ug && k < min {
            return Err(validation(
                format!(
                    "the Stammkapital of a GmbH is at least {min} Euro; below that the company is a UG (haftungsbeschränkt) (§ 5 Abs. 1, § 5a Abs. 1 GmbHG)"
                ),
                format!(
                    "Das Stammkapital einer GmbH beträgt mindestens {}; darunter ist die Gesellschaft eine UG (haftungsbeschränkt) (§ 5 Abs. 1, § 5a Abs. 1 GmbHG).",
                    Sprache::De.eur(min)
                ),
            ));
        }
    }
    Ok(())
}

/// Where the Stammkapital disagrees (warning `stammkapital_weicht_ab`): with the sum of the
/// Nennbeträge (§ 5 Abs. 3 Satz 2 GmbHG), else with the Gezeichnetes Kapital of the books (§ 42
/// Abs. 1 GmbHG, § 272 Abs. 1 HGB; the Konten of position passiva.A.I, never the nicht eingeforderte
/// ausstehende Einlagen). The difference is the other value less the Stammkapital.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Abweichung {
    Nennbetraege(Betrag),
    Buecher(Betrag),
}

pub fn abweichung(stammkapital: Betrag, summe: Betrag, gezeichnet: Betrag) -> Option<Abweichung> {
    if summe != stammkapital {
        Some(Abweichung::Nennbetraege(summe - stammkapital))
    } else if gezeichnet != stammkapital {
        Some(Abweichung::Buecher(gezeichnet - stammkapital))
    } else {
        None
    }
}

/// The proposal of wirtschaftlich Berechtigte from direct holdings (§ 3 Abs. 2 GwG): natural
/// persons above the share; a company among the Gesellschafter is asked about (`mittelbar`) and
/// adds nobody; nobody above the share and no company: the Geschäftsführer (Satz 5, `fiktiv`).
/// Always for the person to confirm.
pub struct Berechtigte {
    pub personen: Vec<String>,
    pub mittelbar: bool,
    pub fiktiv: bool,
}

/// `anteile`: (name, percent, natural person).
pub fn berechtigte(
    ab_prozent: Betrag,
    anteile: &[(String, Betrag, bool)],
    geschaeftsfuehrer: &[String],
) -> Berechtigte {
    let mut je: BTreeMap<&str, Betrag> = BTreeMap::new();
    for (n, p, _) in anteile.iter().filter(|a| a.2) {
        *je.entry(n.as_str()).or_default() += *p;
    }
    let mut personen: Vec<String> = anteile
        .iter()
        .filter(|a| a.2 && je[a.0.as_str()] > ab_prozent)
        .map(|a| a.0.clone())
        .collect();
    personen.dedup();
    let mittelbar = anteile.iter().any(|a| !a.2);
    let fiktiv = personen.is_empty() && !mittelbar && !anteile.is_empty();
    if fiktiv {
        personen = geschaeftsfuehrer.to_vec();
    }
    Berechtigte {
        personen,
        mittelbar,
        fiktiv,
    }
}

/// A split that deviates from the one by Geschäftsanteile (§ 29 Abs. 3 Satz 1 GmbHG), unless the
/// Gesellschaftsvertrag sets another key: (name, amount or percent) on both sides, in any order.
pub fn verteilung_weicht_ab(
    nach_anteilen: &[(String, Betrag)],
    beschluss: &[(String, Betrag)],
    massstab: bool,
) -> bool {
    let mut a = nach_anteilen.to_vec();
    let mut b = beschluss.to_vec();
    a.sort();
    b.sort();
    !massstab && a != b
}

/// The Gesellschaftsvertrag as far as the product reads it, from a day.
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "Gesellschaftsvertrag")]
#[serde(deny_unknown_fields)]
pub struct Vertrag {
    #[serde(rename = "valid_from")]
    pub gueltig_ab: NaiveDate,
    /// The Stammkapital in whole Euro.
    pub stammkapital: Betrag,
    /// Another key of distribution than the Geschäftsanteile, as the articles word it.
    #[serde(default)]
    pub verteilungsmassstab: Option<String>,
    /// The Geschäftsführer by name: proposed as fictitious wirtschaftlich Berechtigte when nobody
    /// else is (§ 3 Abs. 2 Satz 5 GwG).
    #[serde(default)]
    pub geschaeftsfuehrer: Vec<String>,
}

async fn vertrag(ctx: &mut Ctx, am: NaiveDate) -> Result<Option<Vertrag>, Error> {
    let rows: Vec<Option<Value>> =
        sqlx::query_scalar("select wert from pflicht_angabe where schluessel = 'gesellschaftsvertrag' order by nr")
            .fetch_all(ctx.db())
            .await?;
    Ok(rows
        .into_iter()
        .flatten()
        .filter_map(|v| serde_json::from_value::<Vertrag>(v).ok())
        .filter(|v| v.gueltig_ab <= am)
        .max_by_key(|v| v.gueltig_ab))
}

/// The Geschäftsführer by name, as the Gesellschaftsvertrag valid on the day records them.
pub async fn geschaeftsfuehrer(ctx: &mut Ctx, am: NaiveDate) -> Result<Vec<String>, Error> {
    Ok(vertrag(ctx, am).await?.map(|v| v.geschaeftsfuehrer).unwrap_or_default())
}

pub async fn stand(ctx: &mut Ctx, am: NaiveDate) -> Result<Stand, Error> {
    let alle = zeilen(ctx).await?;
    let rows: Vec<(Uuid, Angaben)> = alle.iter().map(|(i, a, _)| (*i, a.clone())).collect();
    let v = am_tag(&rows, am);
    let summe: Betrag = v.iter().map(|(_, a)| a.geschaeftsanteil).sum();
    let vertrag = vertrag(ctx, am).await?;
    let stammkapital = vertrag.as_ref().map_or(summe, |v| v.stammkapital);
    let pct = |n: Betrag| {
        if stammkapital.is_zero() {
            Betrag::ZERO
        } else {
            (n * Betrag::from(100) / stammkapital).round_dp(2)
        }
    };
    let gesellschafter: Vec<Eintrag> = v
        .into_iter()
        .map(|(id, angaben)| Eintrag {
            id,
            prozent: pct(angaben.geschaeftsanteil),
            share_percent: angaben.shares.iter().map(|s| pct(s.nominal)).collect(),
            angaben,
        })
        .collect();
    // The Konten of the Gezeichnetes Kapital: the position passiva.A.I of the Gliederung.
    let betriebe: Vec<Uuid> = sqlx::query_scalar("select id from betrieb").fetch_all(ctx.db()).await?;
    // kb verwaltung/gesellschafter-stammdaten.md, "Folgen für die Software": SKR04 2900-2908, SKR03
    // 0800-0809; erworbene eigene Anteile (2909, 0819) and nicht eingeforderte Einlagen never count.
    let mut kontosaldo = Betrag::ZERO;
    let mut eigene_anteile = Betrag::ZERO;
    for b in betriebe {
        let Ok(plan) = decuma_buchhaltung::journal::plan(ctx, b, am, true).await else {
            continue;
        };
        let eigene = if plan.version.kennung.starts_with("skr03") {
            "0819"
        } else {
            "2909"
        };
        let konten: Vec<String> = plan
            .konten
            .values()
            .filter(|k| k.position.as_deref() == Some("passiva.A.I") && k.nummer != eigene)
            .map(|k| k.nummer.clone())
            .collect();
        let s: (Option<Betrag>, Option<Betrag>) = sqlx::query_as(
            "select sum(case when l.seite = 'haben' then l.betrag else -l.betrag end) filter (where l.konto = any($3)),
                    sum(case when l.seite = 'soll' then l.betrag else -l.betrag end) filter (where l.konto = $4)
               from buchungszeile l join buchung b on b.id = l.buchung_id where b.betrieb_id = $1 and b.datum <= $2",
        )
        .bind(b)
        .bind(am)
        .bind(&konten)
        .bind(eigene)
        .fetch_one(ctx.db())
        .await?;
        kontosaldo += s.0.unwrap_or_default();
        eigene_anteile += s.1.unwrap_or_default();
    }
    if !eigene_anteile.is_zero() {
        ctx.warn(
            "eigene_anteile",
            "The company holds its own shares: how they share in a distribution and in the Stammkapital check depends on your case; a distribution is not split onto the Gesellschafter.",
            "Die Gesellschaft hält eigene Anteile: wie sie an einer Ausschüttung und an der Prüfung des Stammkapitals teilhaben, hängt von deinem Fall ab; eine Ausschüttung wird deshalb nicht auf die Gesellschafter verteilt.",
        );
    }
    let w = crate::kalender::werte(ctx, "offenlegung", am).await?;
    let anteile: Vec<(String, Betrag, bool)> = gesellschafter
        .iter()
        .map(|g| {
            (
                g.angaben.name.clone(),
                g.prozent,
                g.angaben.art == Art::NatuerlichePerson,
            )
        })
        .collect();
    let gf = vertrag
        .as_ref()
        .map(|v| v.geschaeftsfuehrer.clone())
        .unwrap_or_default();
    let ber = berechtigte(w.betrag("wirtschaftlich_berechtigt_ab_prozent"), &anteile, &gf);
    let letzte_mitteilung: Option<NaiveDate> = sqlx::query_scalar(
        "select max((s.daten->>'am')::date) from einreichung e join einreichung_schritt s on s.einreichung_id = e.id
          where e.art = 'registermitteilung' and e.formular = 'transparenzregister' and s.art = 'eingereicht'",
    )
    .fetch_one(ctx.db())
    .await?;
    let letzte = alle.iter().max_by_key(|(_, a, _)| a.gueltig_ab).map(|(_, a, _)| a);
    let geaendert = letzte.map(|a| a.gueltig_ab);
    let sp = ctx.sprache;
    let erinnerung = geaendert
        .filter(|g| letzte_mitteilung.is_none_or(|l| l < *g))
        .map(|_| {
            sp.pick(
                "The Gesellschafter changed after the last notification: check the entry in the Transparenzregister and notify the change without delay (§ 20 Abs. 1 GwG).",
                "Die Gesellschafter haben sich nach der letzten Mitteilung geändert: prüfe den Eintrag im Transparenzregister und teile die Änderung unverzüglich mit (§ 20 Abs. 1 GwG).",
            )
            .to_string()
        });
    let liste_am: Option<NaiveDate> = sqlx::query_scalar(
        "select (wert->>'filed_on')::date from pflicht_angabe where schluessel = 'gesellschafterliste' order by nr desc limit 1",
    )
    .fetch_optional(ctx.db())
    .await?
    .flatten();
    let liste_offen = letzte.is_some_and(|a| !a.notary_involved && liste_am.is_none_or(|l| l < a.gueltig_ab));
    let gesellschafterliste = liste_offen.then(|| {
        sp.pick(
            "Without a notary the Geschäftsführer file the new Gesellschafterliste with the Handelsregister without delay (§ 40 Abs. 1 GmbHG).",
            "Ohne Notar reichen die Geschäftsführer die neue Gesellschafterliste unverzüglich beim Handelsregister ein (§ 40 Abs. 1 GmbHG).",
        )
        .to_string()
    });
    let ab = if gesellschafter.is_empty() {
        None
    } else {
        abweichung(stammkapital, summe, kontosaldo)
    };
    match ab {
        Some(Abweichung::Nennbetraege(d)) => ctx.warn(
            "stammkapital_weicht_ab",
            &format!("The Nennbeträge of the Geschäftsanteile add up to {summe}, the Stammkapital is {stammkapital} (difference {d}; § 5 Abs. 3 GmbHG)."),
            &format!(
                "Die Nennbeträge der Geschäftsanteile ergeben {}, das Stammkapital beträgt {} (Differenz {}; § 5 Abs. 3 GmbHG).",
                Sprache::De.eur(summe),
                Sprache::De.eur(stammkapital),
                Sprache::De.eur(d)
            ),
        ),
        Some(Abweichung::Buecher(d)) => ctx.warn(
            "stammkapital_weicht_ab",
            &format!("The Stammkapital is {stammkapital}, the Gezeichnetes Kapital in the books {kontosaldo} (difference {d})."),
            &format!(
                "Das Stammkapital beträgt {}, das Gezeichnete Kapital in den Büchern {} (Differenz {}).",
                Sprache::De.eur(stammkapital),
                Sprache::De.eur(kontosaldo),
                Sprache::De.eur(d)
            ),
        ),
        None => {}
    }
    Ok(Stand {
        am,
        gesellschafter,
        stammkapital,
        sum_of_shares: summe,
        stammkapital_weicht_ab: ab.is_some(),
        verteilungsmassstab: vertrag.and_then(|v| v.verteilungsmassstab),
        kontosaldo,
        eigene_anteile,
        transparenzregister: Transparenz {
            wirtschaftlich_berechtigte: ber.personen,
            mittelbar: ber.mittelbar,
            fictitious: ber.fiktiv,
            gesellschafterliste,
            gesellschafterliste_filed_on: liste_am,
            letzte_mitteilung,
            erinnerung,
        },
    })
}

async fn kapitalgesellschaft(ctx: &mut Ctx) -> Result<(), Error> {
    if decuma_mandant::mandant::rechtsform(ctx)
        .await?
        .is_some_and(decuma_core::Rechtsform::kapitalgesellschaft)
    {
        return Ok(());
    }
    Err(validation(
        "Geschäftsanteile are recorded for a GmbH or UG; the Gesellschafter of a Personengesellschaft are added with gesellschafter.create",
        "Geschäftsanteile werden für eine GmbH oder UG erfasst; die Gesellschafter einer Personengesellschaft legst du unter Gesellschafter an.",
    ))
}

pub struct Erfassen;

impl Command for Erfassen {
    const NAME: &'static str = "gesellschafter.record";
    const DESCRIPTION: &'static str = "Records a Gesellschafter of a GmbH or UG, or a change of one from a day: name, address, natural person or Kapitalgesellschaft, nominal Geschäftsanteil (0 when leaving), the Kirchensteuermerkmal with its day, the details for the Transparenzregister. Returns the Stand on that day with the Stammkapital check.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Angaben;
    type Output = Stand;
    async fn handle(mut a: Angaben, ctx: &mut Ctx) -> Result<Stand, Error> {
        kapitalgesellschaft(ctx).await?;
        a.name = a.name.trim().to_string();
        if a.name.is_empty() {
            return Err(validation("give the name", "Gib den Namen an."));
        }
        if !a.shares.is_empty() {
            a.geschaeftsanteil = a.shares.iter().map(|s| s.nominal).sum();
        }
        let mut nenn: Vec<Betrag> = a.shares.iter().map(|s| s.nominal).collect();
        nenn.push(a.geschaeftsanteil);
        let w = crate::kalender::werte(ctx, "gesellschafter", a.gueltig_ab.max(ctx.heute())).await?;
        pruefen(&w, true, None, &nenn)?;
        if a.art == Art::Kapitalgesellschaft && (a.kirchensteuermerkmal.is_some() || a.geburtsdatum.is_some()) {
            return Err(validation(
                "a Kapitalgesellschaft has no Kirchensteuermerkmal and no date of birth",
                "Eine Kapitalgesellschaft hat kein Kirchensteuermerkmal und kein Geburtsdatum.",
            ));
        }
        let id = match a.id {
            Some(id) => {
                let da: bool = sqlx::query_scalar("select exists(select 1 from pflicht_angabe where schluessel = $1)")
                    .bind(format!("gesellschafter:{id}"))
                    .fetch_one(ctx.db())
                    .await?;
                if !da {
                    return Err(
                        decuma_commands::Error::new(decuma_commands::Code::NotFound, "no such Gesellschafter")
                            .de("Diesen Gesellschafter gibt es nicht."),
                    );
                }
                id
            }
            None => Uuid::new_v4(),
        };
        a.id = Some(id);
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into pflicht_angabe (mandant_id, id, schluessel, wert, actor, am) values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(format!("gesellschafter:{id}"))
        .bind(serde_json::to_value(&a).map_err(internal)?)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        stand(ctx, a.gueltig_ab.max(ctx.heute())).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StandPayload {
    /// The day; default today.
    #[serde(default)]
    pub am: Option<NaiveDate>,
}

pub struct StandLesen;

impl Command for StandLesen {
    const NAME: &'static str = "gesellschafter.status";
    const DESCRIPTION: &'static str = "The Gesellschafter of a GmbH or UG on a day with their Geschäftsanteile and shares, the Stammkapital against the Gezeichnetes Kapital in the books (warning stammkapital_weicht_ab), and the Transparenzregister: proposed wirtschaftlich Berechtigte of direct holdings, a holding through a company flagged, the last notification and the reminder after a change.";
    const KIND: Kind = Kind::Query;
    type Payload = StandPayload;
    type Output = Stand;
    async fn handle(p: StandPayload, ctx: &mut Ctx) -> Result<Stand, Error> {
        let am = p.am.unwrap_or(ctx.heute());
        stand(ctx, am).await
    }
}

pub struct VertragErfassen;

impl Command for VertragErfassen {
    const NAME: &'static str = "gesellschaftsvertrag.record";
    const DESCRIPTION: &'static str = "Records from a day what the product reads of the Gesellschaftsvertrag of a GmbH or UG: the Stammkapital in whole Euro (a GmbH at least the amount of § 5 Abs. 1 GmbHG), another key of distribution if the articles set one, and the Geschäftsführer by name. Returns the Stand with the check of the Stammkapital against the Geschäftsanteile and the books.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = Vertrag;
    type Output = Stand;
    async fn handle(mut v: Vertrag, ctx: &mut Ctx) -> Result<Stand, Error> {
        kapitalgesellschaft(ctx).await?;
        let ug = decuma_mandant::mandant::rechtsform(ctx).await? == Some(decuma_core::Rechtsform::Ug);
        let w = crate::kalender::werte(ctx, "gesellschafter", v.gueltig_ab.max(ctx.heute())).await?;
        pruefen(&w, ug, Some(v.stammkapital), &[])?;
        v.geschaeftsfuehrer = v
            .geschaeftsfuehrer
            .iter()
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .collect();
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into pflicht_angabe (mandant_id, id, schluessel, wert, actor, am) values ($1, $2, 'gesellschaftsvertrag', $3, $4, $5)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(serde_json::to_value(&v).map_err(internal)?)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        stand(ctx, v.gueltig_ab.max(ctx.heute())).await
    }
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "GesellschafterlisteFiled")]
#[serde(deny_unknown_fields)]
pub struct ListePayload {
    /// The day the Geschäftsführer filed the new Gesellschafterliste with the Handelsregister.
    pub filed_on: NaiveDate,
}

pub struct ListeEingereicht;

impl Command for ListeEingereicht {
    const NAME: &'static str = "gesellschafterliste.record_filed";
    const DESCRIPTION: &'static str = "Records the day the Geschäftsführer filed the new Gesellschafterliste with the Handelsregister (§ 40 Abs. 1 GmbHG); the reminder after a change of the Gesellschafter without a notary ends once the day is on or after the change. Not a day in the future. Returns the Stand of today.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ListePayload;
    type Output = Stand;
    async fn handle(p: ListePayload, ctx: &mut Ctx) -> Result<Stand, Error> {
        kapitalgesellschaft(ctx).await?;
        if p.filed_on > ctx.heute() {
            return Err(validation(
                "the day of filing is not in the future",
                "Der Tag der Einreichung liegt nicht in der Zukunft.",
            ));
        }
        let wert = serde_json::to_value(&p).map_err(internal)?;
        crate::kalender::angabe_schreiben(ctx, "gesellschafterliste", Some(wert)).await?;
        let heute = ctx.heute();
        stand(ctx, heute).await
    }
}
