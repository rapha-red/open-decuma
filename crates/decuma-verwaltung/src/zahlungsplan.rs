//! `steuerzahlungen.plan` (Verwaltung 1, block 3): one row per payment, computed on every read,
//! stored nowhere: the transmitted Voranmeldungen with a payable result, the Sondervorauszahlung,
//! the Vorauszahlungen on their statutory days with the amounts of the last confirmed Bescheid,
//! and the Abschlusszahlungen of confirmed Bescheide. kb verwaltung/steuerzahlungen-und-vorauszahlungen.md.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Kind};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen::{self, Land, Zeitraum};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bescheid::Orte;
use crate::zahlung::{self, Werte};
use crate::{internal, validation};

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Zeile {
    /// Stable key of the row, to record it as paid.
    pub schluessel: String,
    pub steuerart: String,
    /// meldung, sondervorauszahlung, vorauszahlung or bescheid.
    pub art: String,
    pub bezeichnung: String,
    pub gesetzlicher_tag: Option<NaiveDate>,
    /// After the shift of § 108 Abs. 3 AO; none where it is due with an Antrag.
    pub faellig: Option<NaiveDate>,
    /// Finanzamt or Gemeinde.
    pub empfaenger: String,
    /// None until a Vorauszahlungsbescheid is recorded and confirmed.
    pub betrag: Option<Betrag>,
    /// Steuernummer, Steuerart and period, as every transfer needs them.
    pub verwendungszweck: String,
    /// offen or bezahlt.
    pub zustand: String,
    pub gezahlt_am: Option<NaiveDate>,
    pub naechster_schritt: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JahrPayload {
    pub jahr: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Plan {
    pub jahr: i32,
    pub zeilen: Vec<Zeile>,
    /// Statutory days without amounts: the Vorauszahlungsbescheid is missing.
    pub ohne_betrag: usize,
}

async fn werte(ctx: &mut Ctx, kennung: &str, tag: NaiveDate) -> Result<Werte, Error> {
    let v: Option<Value> = sqlx::query_scalar(
        "select inhalt from regelwerk_version where art = 'verwaltung' and kennung = $1 and gueltig_ab <= $2
           and (gueltig_bis is null or gueltig_bis >= $2) order by gueltig_ab desc limit 1",
    )
    .bind(kennung)
    .bind(tag)
    .fetch_optional(ctx.db())
    .await?;
    v.map(|v| Werte::aus(&v)).ok_or_else(|| {
        validation(
            format!("no rule data verwaltung {kennung} for {tag}"),
            "Für diesen Tag sind keine Regeldaten geladen.",
        )
    })
}

fn steuer(s: &str) -> &str {
    match s {
        "koerperschaftsteuer" => "Körperschaftsteuer",
        "gewerbesteuer" => "Gewerbesteuer",
        "umsatzsteuer" => "Umsatzsteuer",
        x => x,
    }
}

const ROEMISCH: [&str; 4] = ["I", "II", "III", "IV"];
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

async fn plan(ctx: &mut Ctx, jahr: i32) -> Result<Plan, Error> {
    let jan =
        NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| validation("no such year", "Dieses Jahr gibt es nicht."))?;
    let w = werte(ctx, "zahlungen", jan).await?;
    let land: Option<Land> = sqlx::query_scalar::<_, Value>(
        "select wert from stammdaten_verlauf where feld = 'finanzamt_land' and gueltig_ab <= $1 order by gueltig_ab desc limit 1",
    )
    .bind(jan)
    .fetch_optional(ctx.db())
    .await?
    .and_then(|v| serde_json::from_value(v).ok());
    let kalender = fristen::kalender(ctx).await?;
    let schieben = |d: NaiveDate| match (kalender.iter().find(|k| k.ab <= d && d <= k.bis), land) {
        (Some(k), Some(l)) => Orte {
            kalender: k,
            finanzamt: l,
            empfaenger: l,
        }
        .frueh(d),
        _ => fristen::verschieben(d, None).0,
    };
    let stnr: String = sqlx::query_scalar::<_, Option<String>>("select steuernummer from mandant")
        .fetch_one(ctx.db())
        .await?
        .unwrap_or_default();
    let mut zeilen = vec![];
    let zeile = |schluessel: String,
                 steuerart: &str,
                 art: &str,
                 bezeichnung: String,
                 gesetzlich: Option<NaiveDate>,
                 faellig,
                 betrag,
                 zeitraum: &str| Zeile {
        verwendungszweck: format!("{stnr} {} {zeitraum}", steuer(steuerart)).trim().to_string(),
        schluessel,
        steuerart: steuerart.into(),
        art: art.into(),
        bezeichnung,
        gesetzlicher_tag: gesetzlich,
        faellig,
        empfaenger: if steuerart == "gewerbesteuer" {
            "Gemeinde"
        } else {
            "Finanzamt"
        }
        .into(),
        betrag,
        zustand: "offen".into(),
        gezahlt_am: None,
        naechster_schritt: None,
    };

    // Voranmeldungen transmitted with a payable Kennzahl 83, due in this year.
    let va: Vec<(String, NaiveDate, NaiveDate, Option<String>)> = sqlx::query_as(
        "select distinct on (t.meldung) t.meldung, u.von, u.bis, u.stand -> 'werte' ->> '83'
           from uebermittelt t join uebermittlung u on u.id = t.uebermittlung_id
          where u.meldungsart = 'umsatzsteuer_voranmeldung' order by t.meldung, t.version desc",
    )
    .fetch_all(ctx.db())
    .await?;
    for (meldung, von, bis, kz83) in va {
        let Some(b) = kz83
            .and_then(|k| k.parse::<Betrag>().ok())
            .filter(|b| *b > Betrag::ZERO)
        else {
            continue;
        };
        let f = fristen::frist_der_meldung(ctx, fristen::UMSATZSTEUER_VORANMELDUNG, Zeitraum { von, bis }).await?;
        let tag = f.zahlung_bis.unwrap_or(f.abgabe_bis);
        if tag.year() != jahr {
            continue;
        }
        let k = if von.month() == bis.month() {
            format!("{} {}", MONATE[von.month0() as usize], von.year())
        } else {
            format!("{}. Quartal {}", (bis.month() - 1) / 3 + 1, bis.year())
        };
        zeilen.push(zeile(
            meldung,
            "umsatzsteuer",
            "meldung",
            format!("Umsatzsteuer {k}"),
            None,
            Some(tag),
            Some(b),
            &k,
        ));
    }

    // The Sondervorauszahlung of the year (with the Antrag of the year, § 48 UStDV).
    let svz: Option<(Betrag, NaiveDate)> = sqlx::query_as(
        "select betrag, angemeldet_am from sondervorauszahlung where jahr = $1 order by erfasst_am desc limit 1",
    )
    .bind(jahr)
    .fetch_optional(ctx.db())
    .await?;
    if let Some((b, am)) = svz {
        let roh = NaiveDate::from_ymd_opt(jahr, 2, 10).filter(|d| am <= *d);
        zeilen.push(zeile(
            format!("svz-{jahr}"),
            "umsatzsteuer",
            "sondervorauszahlung",
            format!("Sondervorauszahlung {jahr}"),
            roh,
            Some(roh.map_or(am, schieben)),
            Some(b),
            &jahr.to_string(),
        ));
    }

    // Vorauszahlungen on the statutory days; amounts of the newest confirmed Bescheid naming the day.
    let vz: Vec<(String, Value)> = sqlx::query_as(
        "select b.steuerart, v from bescheid b join bescheid_bestaetigung c on c.bescheid_id = b.id,
                jsonb_array_elements(b.angaben -> 'neue_vorauszahlungen') v order by b.datum, b.erfasst_am",
    )
    .fetch_all(ctx.db())
    .await?;
    for (steuerart, n, tag) in zahlung::termine(&w, jahr) {
        let betrag = vz
            .iter()
            .rev()
            .find(|(s, v)| s == steuerart && v["termin"].as_str().and_then(|t| t.parse().ok()) == Some(tag))
            .and_then(|(_, v)| v["betrag"].as_str()?.parse().ok());
        let mut z = zeile(
            format!("vz-{steuerart}-{jahr}-{n}"),
            steuerart,
            "vorauszahlung",
            format!("{}-Vorauszahlung {}", steuer(steuerart), ROEMISCH[n - 1]),
            Some(tag),
            Some(schieben(tag)),
            betrag,
            &format!("{jahr} {}", ROEMISCH[n - 1]),
        );
        if betrag.is_none() {
            z.naechster_schritt = Some(
                ctx.sprache
                    .pick("Record the Vorauszahlungsbescheid.", "Vorauszahlungsbescheid erfassen")
                    .into(),
            );
        }
        zeilen.push(z);
    }

    // Abschlusszahlungen of confirmed Bescheide.
    let ids: Vec<Uuid> = sqlx::query_scalar("select bescheid_id from bescheid_bestaetigung")
        .fetch_all(ctx.db())
        .await?;
    for id in ids {
        let b = crate::bescheide::laden(ctx, id).await?;
        for (n, z) in b
            .zahlungen
            .iter()
            .enumerate()
            .filter(|(_, z)| z.bezeichnung.starts_with("Abschluss"))
        {
            if z.faellig.is_some_and(|f| f.year() == jahr) {
                zeilen.push(zeile(
                    format!("bescheid-{id}-{n}"),
                    &b.steuerart,
                    "bescheid",
                    z.bezeichnung.clone(),
                    None,
                    z.faellig,
                    Some(z.betrag),
                    &b.jahr.to_string(),
                ));
            }
        }
    }

    // The withheld taxes of a distribution, due on the day of receipt; they cannot be deferred.
    for (tag, b) in crate::ausschuettungen::plan_zeilen(ctx, jahr).await? {
        zeilen.push(zeile(
            format!("kapest-{tag}"),
            "kapitalertragsteuer",
            "anmeldung",
            format!(
                "Kapitalertragsteuer mit Solidaritätszuschlag und Kirchensteuer, Zufluss {}",
                ctx.sprache.tag(tag)
            ),
            Some(tag),
            Some(tag),
            Some(b),
            &ctx.sprache.tag(tag),
        ));
    }

    let bezahlt: Vec<(String, NaiveDate)> = sqlx::query_as("select schluessel, gezahlt_am from steuerzahlung")
        .fetch_all(ctx.db())
        .await?;
    for z in &mut zeilen {
        if let Some((_, am)) = bezahlt.iter().find(|(k, _)| *k == z.schluessel) {
            z.zustand = "bezahlt".into();
            z.gezahlt_am = Some(*am);
        }
    }
    zeilen.sort_by_key(|z| z.faellig);
    let ohne_betrag = zeilen.iter().filter(|z| z.betrag.is_none()).count();
    Ok(Plan {
        jahr,
        zeilen,
        ohne_betrag,
    })
}

pub struct PlanLesen;

impl Command for PlanLesen {
    const NAME: &'static str = "steuerzahlungen.plan";
    const DESCRIPTION: &'static str = "The payments of a year, one row each: Steuerart, kind, statutory and due day, recipient, amount, reference for the transfer and state. Computed on every read.";
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = Plan;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Plan, Error> {
        plan(ctx, p.jahr).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VermerkenPayload {
    pub jahr: i32,
    /// `schluessel` of the row.
    pub schluessel: String,
    /// The day the payment counts as made (the credit at the Finanzamt).
    pub gezahlt_am: NaiveDate,
    /// The imported Bankumsatz it was paid with.
    #[serde(default)]
    pub bankumsatz_id: Option<Uuid>,
    /// A Buchung of the payment made by hand: linked, never booked twice.
    #[serde(default)]
    pub buchung_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Vermerkt {
    pub zeile: Zeile,
    /// The Säumniszuschlag to expect when credited after the Schonfrist (§ 240 AO).
    pub saeumniszuschlag: Option<Betrag>,
}

pub struct Vermerken;

impl Command for Vermerken {
    const NAME: &'static str = "steuerzahlung.vermerken";
    const DESCRIPTION: &'static str = "Records a row of the payment plan as paid on a day, optionally linked to its Bankumsatz or Buchung; a row is settled once. A credit after the Schonfrist warns with the Säumniszuschlag to expect.";
    type Payload = VermerkenPayload;
    type Output = Vermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<Vermerkt, Error> {
        let pl = plan(ctx, p.jahr).await?;
        let z = pl
            .zeilen
            .into_iter()
            .find(|z| z.schluessel == p.schluessel)
            .ok_or_else(|| {
                Error::new(Code::NotFound, "no such row of the payment plan").de("Diese Zahlung steht nicht im Plan.")
            })?;
        if z.zustand == "bezahlt" {
            return Err(Error::new(Code::Conflict, "this payment is recorded already")
                .de("Diese Zahlung ist schon festgehalten.")
                .next("Nothing to do.")
                .next_de("Nichts zu tun"));
        }
        let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
        sqlx::query(
            "insert into steuerzahlung (mandant_id, schluessel, gezahlt_am, bankumsatz_id, buchung_id, actor, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ctx.target.id())
        .bind(&p.schluessel)
        .bind(p.gezahlt_am)
        .bind(p.bankumsatz_id)
        .bind(p.buchung_id)
        .bind(actor)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        let mut saeumniszuschlag = None;
        if let (Some(f), Some(b)) = (z.faellig, z.betrag) {
            let w = werte(ctx, "zahlungen", f).await?;
            let s = zahlung::saeumniszuschlag(&w, b, f, None, p.gezahlt_am, zahlung::Weg::Ueberweisung, |d| {
                fristen::verschieben(d, None).0
            });
            if s.saeumniszuschlag > Betrag::ZERO {
                let de = format!(
                    "Gutschrift nach der Schonfrist: zu erwarten ist ein Säumniszuschlag von {} ({} angefangene Monate, 1 Prozent des auf 50 Euro abgerundeten Betrags; § 240 AO).",
                    ctx.sprache.eur(s.saeumniszuschlag),
                    s.angefangene_monate
                );
                ctx.warn(
                    "zahlung_nach_schonfrist",
                    &format!(
                        "Credited after the Schonfrist: expect a Säumniszuschlag of {}.",
                        s.saeumniszuschlag
                    ),
                    &de,
                );
                saeumniszuschlag = Some(s.saeumniszuschlag);
            }
        }
        let zeile = plan(ctx, p.jahr)
            .await?
            .zeilen
            .into_iter()
            .find(|x| x.schluessel == p.schluessel)
            .ok_or_else(|| internal("row vanished"))?;
        Ok(Vermerkt {
            zeile,
            saeumniszuschlag,
        })
    }
}
