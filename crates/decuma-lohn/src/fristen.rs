//! The payroll tasks of a year in the Fristen of the Mandant and in the payroll calendar (#133
//! block 6): per month the retrieval of the ELStAM changes (§ 39e Abs. 5 EStG), the Beitragsnachweis
//! per Einzugsstelle with the due day of the contributions (§ 23 Abs. 1, § 28f Abs. 3 SGB IV), the
//! Lohnsteuer-Anmeldung per Anmeldungszeitraum with its payment (§ 41a EStG), and the reports to
//! the Sozialversicherung with their Fristen (DEÜV). Days of the SV are computed from Bankarbeitstage
//! or counted from an event and never moved later (kb lohn/meldungen-zur-sozialversicherung.md,
//! "Fristberechnung").

use std::collections::BTreeMap;

use chrono::{Datelike, Months, NaiveDate};
use decuma_commands::{Command, Ctx, Error, Kind, Sprache};
use decuma_core::Uuid;
use decuma_mandant::fristen::{self, Frist, Lage};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::befehle::{Anmeldungszeitraum, Stand, internal, monatsende};
use crate::monat::Art;

/// The kinds of payroll Fristen (`meldungsart`).
pub const ELSTAM: &str = "elstam";
pub const BEITRAGSNACHWEIS: &str = "beitragsnachweis";
pub const SV_MELDUNG: &str = "sv_meldung";

fn eintrag(
    ctx: &Ctx,
    art: &str,
    titel: String,
    (von, bis): (NaiveDate, NaiveDate),
    (abgabe_bis, zahlung_bis): (NaiveDate, Option<NaiveDate>),
    norm: &str,
    erledigt: bool,
) -> Frist {
    let heute = ctx.heute();
    Frist {
        meldungsart: art.into(),
        zeitraum: fristen::ZeitraumInfo {
            von,
            bis,
            kennung: titel,
        },
        dauerfristverlaengerung: false,
        abgabe_bis,
        zahlung_bis,
        schonfrist_bis: None,
        verschoben: vec![],
        feiertagspruefung: fristen::Feiertagspruefung::VerschiebungNichtAngewandt,
        hinweis: String::new(),
        lage: if erledigt {
            Lage::Erledigt
        } else {
            fristen::lage_am(heute, abgabe_bis)
        },
        tage: (abgabe_bis - heute).num_days(),
        folge: None,
        folge_ohne_zahllast: None,
        norm: norm.into(),
        quelle_url: String::new(),
        antrag_id: None,
        bescheid_id: None,
        anlagen: vec![],
        conditional: false,
        amount: None,
        voluntary: false,
        remind_on: None,
    }
}

/// The persons of a Betrieb employed in a month, with the state at its end.
pub(crate) async fn beschaeftigt(ctx: &mut Ctx, b: Uuid, m: NaiveDate) -> Result<Vec<(Uuid, String, Stand)>, Error> {
    let ende = monatsende(m);
    let rows: Vec<(Uuid, String, Value)> = sqlx::query_as(
        "select a.id, a.name, s.daten from arbeitnehmer a
           join lateral (select daten from arbeitnehmer_stand where arbeitnehmer_id = a.id and gueltig_ab <= $2
                         order by gueltig_ab desc, nr desc limit 1) s on true
          where a.betrieb_id = $1 order by a.personalnummer",
    )
    .bind(b)
    .bind(ende)
    .fetch_all(ctx.db())
    .await?;
    let mut out = vec![];
    for (id, name, d) in rows {
        let s: Stand = serde_json::from_value(d).map_err(internal)?;
        if s.beginn <= ende && s.ende.is_none_or(|e| e >= m) {
            out.push((id, name, s));
        }
    }
    Ok(out)
}

/// The Einzugsstelle (its key in the Beitragsnachweis) of a person with contributions in a month.
async fn einzugsstelle(ctx: &mut Ctx, s: &Stand, ende: NaiveDate) -> Result<Option<String>, Error> {
    if s.art == Art::Minijob {
        return Ok(Some("Minijob-Zentrale".into()));
    }
    let ohne_sv = s.art == Art::Geschaeftsfuehrer && s.sv.beschaeftigter == Some(false);
    let Some(k) = s.krankenkasse_id.filter(|_| !ohne_sv) else {
        return Ok(None);
    };
    Ok(sqlx::query_scalar(
        "select betriebsnummer from krankenkasse where id = $1 order by gueltig_ab <= $2 desc, gueltig_ab desc limit 1",
    )
    .bind(k)
    .bind(ende)
    .fetch_optional(ctx.db())
    .await?)
}

async fn vermerkt(ctx: &mut Ctx, b: Uuid, schluessel: &str) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from sv_meldung_vermerk where betrieb_id = $1 and schluessel = $2 and zurueckgenommen_am is null)",
    )
    .bind(b)
    .bind(schluessel)
    .fetch_one(ctx.db())
    .await?)
}

/// The payroll Fristen of every Betrieb with Arbeitnehmer for a calendar year.
pub async fn fristen(ctx: &mut Ctx, jahr: i32) -> Result<Vec<Frist>, Error> {
    let betriebe: Vec<Uuid> = sqlx::query_scalar("select distinct betrieb_id from arbeitnehmer")
        .fetch_all(ctx.db())
        .await?;
    let mut out = vec![];
    for b in betriebe {
        out.extend(betrieb(ctx, b, jahr).await?);
    }
    out.sort_by_key(|f| f.abgabe_bis);
    Ok(out)
}

async fn betrieb(ctx: &mut Ctx, b: Uuid, jahr: i32) -> Result<Vec<Frist>, Error> {
    let Some(jan) = NaiveDate::from_ymd_opt(jahr, 1, 1) else {
        return Ok(vec![]);
    };
    let sp = ctx.sprache;
    let kalender = fristen::kalender(ctx).await?;
    let mut out = vec![];
    let mut monate_mit_lohn = vec![];
    for i in 0..12 {
        let m = jan + Months::new(i);
        let ende = monatsende(m);
        let personen = beschaeftigt(ctx, b, m).await?;
        if personen.is_empty() {
            continue;
        }
        monate_mit_lohn.push(m);
        let monat = sp.monat(m);
        // ELStAM: the changes are asked for monthly, before the run of the month.
        let mut alle_abgerufen = true;
        for (id, _, s) in &personen {
            alle_abgerufen &= crate::elstam::zuletzt(ctx, *id, s).await? >= m;
        }
        out.push(eintrag(
            ctx,
            ELSTAM,
            match sp {
                Sprache::De => format!("ELStAM-Änderungen abrufen {monat}"),
                Sprache::En => format!("Retrieve the ELStAM changes {monat}"),
            },
            (m, ende),
            (ende, None),
            "§ 39e Abs. 5 EStG",
            alle_abgerufen,
        ));
        // Beitragsnachweis per Einzugsstelle; no day without the holidays of its seat.
        let mut stellen = BTreeMap::new();
        for (_, _, s) in &personen {
            if let Some(k) = einzugsstelle(ctx, s, ende).await? {
                stellen.insert(k, ());
            }
        }
        let w = crate::befehle::werte(ctx, ende).await.ok();
        for key in stellen.into_keys() {
            let Some(w) = &w else { continue };
            let st = crate::zahlung::einzugsstelle(ctx, &key, w, ende, false).await?;
            let Some(t) = st.sitz.and_then(|l| fristen::sv_termine(m, &kalender, l).ok()) else {
                continue;
            };
            let schluessel = format!("bn-{}-{key}", m.format("%Y-%m"));
            let erledigt = vermerkt(ctx, b, &schluessel).await?;
            out.push(eintrag(
                ctx,
                BEITRAGSNACHWEIS,
                format!("Beitragsnachweis {monat}, {}", st.name),
                (m, ende),
                (t.beitragsnachweis_bis, Some(t.faellig)),
                "§ 28f Abs. 3, § 23 Abs. 1 SGB IV",
                erledigt,
            ));
        }
    }
    // The Lohnsteuer-Anmeldung per Anmeldungszeitraum with a month of wages, once confirmed.
    let mut perioden: BTreeMap<String, (NaiveDate, NaiveDate)> = BTreeMap::new();
    let mut land = None;
    for m in &monate_mit_lohn {
        let Some(e) = crate::zahlung::einstellungen(ctx, b, monatsende(*m)).await? else {
            continue;
        };
        let Some(art) = e.anmeldungszeitraum else { continue };
        land = serde_json::from_value(Value::String(e.land.clone())).ok();
        let (von, n, kennung) = match art {
            Anmeldungszeitraum::Monat => (*m, 1, m.format("%Y-%m").to_string()),
            Anmeldungszeitraum::Vierteljahr => (
                NaiveDate::from_ymd_opt(jahr, m.month0() / 3 * 3 + 1, 1).unwrap(),
                3,
                format!("{jahr}-Q{}", m.month0() / 3 + 1),
            ),
            Anmeldungszeitraum::Jahr => (jan, 12, jahr.to_string()),
        };
        perioden.insert(kennung, (von, monatsende(von + Months::new(n - 1))));
    }
    for (kennung, (von, bis)) in perioden {
        let Ok(mut f) =
            fristen::frist_mit_land(ctx, crate::anmeldung::MELDUNGSART, fristen::Zeitraum { von, bis }, land).await
        else {
            continue;
        };
        let gesendet: bool = sqlx::query_scalar("select exists(select 1 from uebermittelt where meldung = $1)")
            .bind(format!("lsta-{kennung}-{b}"))
            .fetch_one(ctx.db())
            .await?;
        if gesendet {
            f.lage = Lage::Erledigt;
            f.clear_consequence();
        }
        out.push(f);
    }
    // The reports to the Sozialversicherung with a Frist (the Beitragsnachweise are above).
    for x in crate::jahresende::liste(ctx, b, jahr).await? {
        let Some(frist) = x.frist.filter(|_| x.art != crate::jahresende::SvArt::Beitragsnachweis) else {
            continue;
        };
        out.push(eintrag(
            ctx,
            SV_MELDUNG,
            x.titel.clone(),
            (jan, NaiveDate::from_ymd_opt(jahr, 12, 31).unwrap()),
            (frist, None),
            &x.norm,
            x.vermerk.is_some(),
        ));
    }
    Ok(out)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CalendarPayload {
    #[serde(default)]
    pub betrieb_id: Option<Uuid>,
    #[serde(rename = "year")]
    pub jahr: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Calendar {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// By day: the same entries `frist.list` shows for payroll.
    pub fristen: Vec<Frist>,
}

pub struct CalendarQuery;

impl Command for CalendarQuery {
    const NAME: &'static str = "payroll.calendar";
    const DESCRIPTION: &'static str = "The payroll calendar of a year: per month the check of the ELStAM changes, the Beitragsnachweis per Einzugsstelle with the due day of the contributions, the Lohnsteuer-Anmeldung with its payment, and the reports to the Sozialversicherung with their Fristen, each with its state. The same entries appear in frist.list.";
    const KIND: Kind = Kind::Query;
    type Payload = CalendarPayload;
    type Output = Calendar;
    async fn handle(p: CalendarPayload, ctx: &mut Ctx) -> Result<Calendar, Error> {
        let b = crate::befehle::betrieb(ctx, p.betrieb_id).await?;
        let mut fristen = betrieb(ctx, b, p.jahr).await?;
        fristen.sort_by_key(|f| f.abgabe_bis);
        Ok(Calendar { jahr: p.jahr, fristen })
    }
}
