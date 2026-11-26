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
    /// The nominal Geschäftsanteil in Euro; 0 when the Gesellschafter left.
    pub geschaeftsanteil: Betrag,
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

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "GesellschafterStand")]
pub struct Eintrag {
    pub id: Uuid,
    #[serde(flatten)]
    pub angaben: Angaben,
    /// Share of the Stammkapital in percent (two decimals).
    #[serde(rename = "percent")]
    pub prozent: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Transparenz {
    /// Natural persons holding directly more than the share of § 3 Abs. 2 GwG.
    pub wirtschaftlich_berechtigte: Vec<String>,
    /// A Gesellschafter is a company: who stands behind it is not derived.
    pub mittelbar: bool,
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
    /// The sum of the Geschäftsanteile.
    pub stammkapital: Betrag,
    /// The balance of the Konten of the Gezeichnetes Kapital on the day (Haben minus Soll).
    pub kontosaldo: Betrag,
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

/// The shares in percent of the Stammkapital (two decimals).
pub fn prozente(v: &[(Uuid, Angaben)]) -> Vec<Betrag> {
    let summe: Betrag = v.iter().map(|(_, a)| a.geschaeftsanteil).sum();
    v.iter()
        .map(|(_, a)| {
            if summe.is_zero() {
                Betrag::ZERO
            } else {
                (a.geschaeftsanteil * Betrag::from(100) / summe).round_dp(2)
            }
        })
        .collect()
}

pub async fn stand(ctx: &mut Ctx, am: NaiveDate) -> Result<Stand, Error> {
    let alle = zeilen(ctx).await?;
    let rows: Vec<(Uuid, Angaben)> = alle.iter().map(|(i, a, _)| (*i, a.clone())).collect();
    let v = am_tag(&rows, am);
    let p = prozente(&v);
    let gesellschafter: Vec<Eintrag> = v
        .into_iter()
        .zip(p)
        .map(|((id, angaben), prozent)| Eintrag { id, angaben, prozent })
        .collect();
    let stammkapital: Betrag = gesellschafter.iter().map(|g| g.angaben.geschaeftsanteil).sum();
    // The Konten of the Gezeichnetes Kapital: the position passiva.A.I of the Gliederung.
    let betriebe: Vec<Uuid> = sqlx::query_scalar("select id from betrieb").fetch_all(ctx.db()).await?;
    let mut kontosaldo = Betrag::ZERO;
    for b in betriebe {
        let Ok(plan) = decuma_buchhaltung::journal::plan(ctx, b, am, true).await else {
            continue;
        };
        let konten: Vec<String> = plan
            .konten
            .values()
            .filter(|k| k.position.as_deref() == Some("passiva.A.I"))
            .map(|k| k.nummer.clone())
            .collect();
        let s: Option<Betrag> = sqlx::query_scalar(
            "select sum(case when l.seite = 'haben' then l.betrag else -l.betrag end) from buchungszeile l
               join buchung b on b.id = l.buchung_id where b.betrieb_id = $1 and b.datum <= $2 and l.konto = any($3)",
        )
        .bind(b)
        .bind(am)
        .bind(&konten)
        .fetch_one(ctx.db())
        .await?;
        kontosaldo += s.unwrap_or_default();
    }
    let w = crate::kalender::werte(ctx, "offenlegung", am).await?;
    let anteile: Vec<(String, Betrag)> = gesellschafter
        .iter()
        .filter(|g| g.angaben.art == Art::NatuerlichePerson)
        .map(|g| (g.angaben.name.clone(), g.prozent))
        .collect();
    let berechtigte = crate::offenlegung::wirtschaftlich_berechtigte(&w, &anteile)
        .into_iter()
        .map(String::from)
        .collect();
    let mittelbar = gesellschafter.iter().any(|g| g.angaben.art == Art::Kapitalgesellschaft);
    let letzte_mitteilung: Option<NaiveDate> = sqlx::query_scalar(
        "select max((s.daten->>'am')::date) from einreichung e join einreichung_schritt s on s.einreichung_id = e.id
          where e.art = 'registermitteilung' and e.formular = 'transparenzregister' and s.art = 'eingereicht'",
    )
    .fetch_one(ctx.db())
    .await?;
    let geaendert = alle.iter().map(|(_, a, _)| a.gueltig_ab).max();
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
    if !gesellschafter.is_empty() && kontosaldo != stammkapital {
        let de = format!(
            "Die Geschäftsanteile ergeben {}, das Gezeichnete Kapital in den Büchern {}.",
            Sprache::De.eur(stammkapital),
            Sprache::De.eur(kontosaldo)
        );
        ctx.warn(
            "stammkapital_weicht_ab",
            &format!(
                "The Geschäftsanteile add up to {stammkapital}, the Gezeichnetes Kapital in the books is {kontosaldo}."
            ),
            &de,
        );
    }
    Ok(Stand {
        am,
        gesellschafter,
        stammkapital,
        kontosaldo,
        transparenzregister: Transparenz {
            wirtschaftlich_berechtigte: berechtigte,
            mittelbar,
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
    const NAME: &'static str = "gesellschafter.erfassen";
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
        if a.geschaeftsanteil < Betrag::ZERO || a.geschaeftsanteil.scale() > 2 {
            return Err(validation(
                "the Geschäftsanteil is an amount of at least 0",
                "Der Geschäftsanteil ist ein Betrag ab 0.",
            ));
        }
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
    const NAME: &'static str = "gesellschafter.stand";
    const DESCRIPTION: &'static str = "The Gesellschafter of a GmbH or UG on a day with their Geschäftsanteile and shares, the Stammkapital against the Gezeichnetes Kapital in the books (warning stammkapital_weicht_ab), and the Transparenzregister: proposed wirtschaftlich Berechtigte of direct holdings, a holding through a company flagged, the last notification and the reminder after a change.";
    const KIND: Kind = Kind::Query;
    type Payload = StandPayload;
    type Output = Stand;
    async fn handle(p: StandPayload, ctx: &mut Ctx) -> Result<Stand, Error> {
        let am = p.am.unwrap_or(ctx.heute());
        stand(ctx, am).await
    }
}
