//! An Androhung of an Ordnungsgeld as a Vorgang (Verwaltung 1, block 7; kb verwaltung/offenlegung-
//! feststellung-transparenzregister.md, "Ordnungsgeldverfahren, § 335 HGB"): recorded with the day it
//! arrived and the threatened amount; the six weeks follow (unshifted: whether a weekend moves them is
//! not settled, the earlier day is safe) and stay a Frist until the Offenlegung of that year is
//! recorded. The amounts after the six weeks come from rule data; the costs of the procedure are
//! named in the Androhung itself. Whether to object depends on the case.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::offenlegung::{self as o, Erfuellt};
use crate::{internal, validation};

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AndrohungPayload {
    /// The business year whose Jahresabschluss is to be disclosed.
    pub geschaeftsjahr: i32,
    /// The day the Androhung arrived.
    pub zugang_am: NaiveDate,
    /// The Ordnungsgeld threatened.
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    /// The Androhung in the Belegablage.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Androhung {
    pub id: Uuid,
    #[serde(flatten)]
    pub angaben: AndrohungPayload,
    /// The last day of the six weeks after the arrival.
    pub nachfrist_bis: NaiveDate,
    /// Disclosed within the six weeks: no Ordnungsgeld.
    pub in_der_nachfrist: Betrag,
    /// Disclosed later, before the decision: the reduced amount of the size class.
    pub danach: Betrag,
    /// Not disclosed: the threatened amount, and the procedure repeats.
    pub nicht: Betrag,
    pub offengelegt_am: Option<NaiveDate>,
    #[serde(rename = "notices")]
    pub hinweise: Vec<String>,
}

fn zwei(mut b: Betrag) -> Betrag {
    b.rescale(2);
    b
}

async fn laden(ctx: &mut Ctx, id: Uuid, a: AndrohungPayload) -> Result<Androhung, Error> {
    let w = crate::kalender::werte(ctx, "offenlegung", a.zugang_am).await?;
    let st = decuma_abschluss::befehle::stand(ctx, a.geschaeftsjahr).await?;
    let klasse = st
        .as_ref()
        .and_then(|s| s.groessenklasse)
        .map(|k| match k {
            decuma_abschluss::groesse::Klasse::Kleinst => "kleinst",
            decuma_abschluss::groesse::Klasse::Klein => "klein",
            _ => "uebrige",
        })
        .unwrap_or("uebrige");
    let weg = st.as_ref().and_then(|s| s.offenlegung_weg.clone());
    let spaet = if weg.as_deref() == Some("hinterlegung") {
        Erfuellt::Hinterlegt
    } else {
        Erfuellt::Veroeffentlicht
    };
    let sp = ctx.sprache;
    Ok(Androhung {
        id,
        nachfrist_bis: o::nachfrist(&w, a.zugang_am),
        in_der_nachfrist: zwei(o::ordnungsgeld(&w, a.betrag, klasse, Erfuellt::InDerNachfrist)),
        danach: zwei(o::ordnungsgeld(&w, a.betrag, klasse, spaet)),
        nicht: zwei(o::ordnungsgeld(&w, a.betrag, klasse, Erfuellt::Nicht)),
        offengelegt_am: st.and_then(|s| s.offengelegt_am),
        hinweise: vec![
            sp.pick(
                "The costs of the procedure are named in the Androhung; they are due even when you disclose within the six weeks.",
                "Die Kosten des Verfahrens stehen in der Androhung; sie fallen auch an, wenn du innerhalb der sechs Wochen offenlegst.",
            )
            .into(),
            sp.pick(
                "Whether to lodge an Einspruch against the Androhung depends on your case.",
                "Ob du Einspruch gegen die Androhung einlegst, hängt von deinem Fall ab.",
            )
            .into(),
        ],
        angaben: a,
    })
}

async fn alle(ctx: &mut Ctx) -> Result<Vec<(Uuid, AndrohungPayload)>, Error> {
    let rows: Vec<(String, Option<Value>)> =
        sqlx::query_as("select schluessel, wert from pflicht_angabe where schluessel like 'androhung:%' order by nr")
            .fetch_all(ctx.db())
            .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(k, v)| {
            Some((
                k.strip_prefix("androhung:")?.parse().ok()?,
                serde_json::from_value(v?).ok()?,
            ))
        })
        .collect())
}

pub struct Erfassen;

impl Command for Erfassen {
    const NAME: &'static str = "androhung.record";
    const DESCRIPTION: &'static str = "Records an Androhung of an Ordnungsgeld for not disclosing a Jahresabschluss, with the day it arrived and the amount: the six weeks become a Frist until the Offenlegung is recorded, and the amounts after them are returned.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AndrohungPayload;
    type Output = Androhung;
    async fn handle(a: AndrohungPayload, ctx: &mut Ctx) -> Result<Androhung, Error> {
        if a.betrag <= Betrag::ZERO {
            return Err(validation("the amount is positive", "Der Betrag ist positiv."));
        }
        let id = Uuid::new_v4();
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into pflicht_angabe (mandant_id, id, schluessel, wert, actor, am) values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(format!("androhung:{id}"))
        .bind(serde_json::to_value(&a).map_err(internal)?)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        let x = laden(ctx, id, a).await?;
        let de = format!(
            "Legst du bis {} offen, entfällt das Ordnungsgeld; danach sind es {}, ohne Offenlegung {} (§ 335 Abs. 4 HGB).",
            Sprache::De.tag(x.nachfrist_bis),
            Sprache::De.eur(x.danach),
            Sprache::De.eur(x.nicht)
        );
        ctx.warn(
            "ordnungsgeld_droht",
            &format!(
                "Disclose by {}: then no Ordnungsgeld; later {}, without disclosure {} (§ 335 Abs. 4 HGB).",
                x.nachfrist_bis, x.danach, x.nicht
            ),
            &de,
        );
        Ok(x)
    }
}

pub use decuma_commands::chain::Leer;

pub struct Liste;

impl Command for Liste {
    const NAME: &'static str = "androhung.list";
    const DESCRIPTION: &'static str = "The recorded Androhungen of an Ordnungsgeld with their six weeks, the amounts after them and whether the Offenlegung is recorded.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Androhung>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Androhung>, Error> {
        let mut v = vec![];
        for (id, a) in alle(ctx).await? {
            v.push(laden(ctx, id, a).await?);
        }
        Ok(v)
    }
}

/// The six weeks of each open Androhung in `frist.list`.
pub async fn fristen(ctx: &mut Ctx, jahr: i32) -> Result<Vec<fristen::Frist>, Error> {
    let mut out = vec![];
    for (id, a) in alle(ctx).await? {
        let x = laden(ctx, id, a).await?;
        if x.offengelegt_am.is_some() || x.nachfrist_bis.year() != jahr {
            continue;
        }
        let heute = ctx.heute();
        let lage = fristen::lage_am(heute, x.nachfrist_bis);
        out.push(fristen::Frist {
            meldungsart: "androhung".into(),
            zeitraum: fristen::ZeitraumInfo {
                von: x.angaben.zugang_am,
                bis: x.nachfrist_bis,
                kennung: format!("Offenlegung {} nach Androhung", x.angaben.geschaeftsjahr),
            },
            dauerfristverlaengerung: false,
            abgabe_bis: x.nachfrist_bis,
            zahlung_bis: None,
            schonfrist_bis: None,
            verschoben: vec![],
            feiertagspruefung: fristen::Feiertagspruefung::VerschiebungNichtAngewandt,
            hinweis: String::new(),
            lage,
            tage: (x.nachfrist_bis - heute).num_days(),
            folge: None,
            folge_ohne_zahllast: None,
            norm: "§ 335 Abs. 3 und 4 HGB".into(),
            quelle_url: "https://www.gesetze-im-internet.de/hgb/__335.html".into(),
            antrag_id: None,
            bescheid_id: None,
            anlagen: vec![],
            conditional: false,
            amount: None,
            voluntary: false,
            remind_on: None,
        });
    }
    Ok(out)
}
