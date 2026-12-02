//! The Commands and queries of Year-end 1. Names: `anlage.*`, `abschluss.*`, `abschlussbuchung.*`,
//! `jahresabschluss.*`, `jahr.*`. The computations are the pure modules of this crate; here they
//! meet the Journal and the records.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use decuma_auswertung::{Basis, Berichtsabfrage, Form, Knoten};
use decuma_buchhaltung::anlage::{Anlageart, Behandlung, Grenzen, Rundung, Wahl};
use decuma_buchhaltung::journal::{self, EigenbelegEingabe, Neu, Plan, Seite, Zeile};
use decuma_buchhaltung::sperre::{self, Lage};
use decuma_commands::liste::Format;
use decuma_commands::{Actor, Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::afa::{self, Herkunft, Linear};
use crate::buchungen::{self, Art, Markierung, Zeile as BZeile};
use crate::groesse::{self, Klasse, Merkmale};
use crate::pruefen::{self, OffenerBeleg};
use crate::regeln::Regeln;
use crate::steuern::{self, Eingaben, Vorauszahlungen};
use crate::verzeichnis::{self, Anlage, Frage, Spiegelzeile};
use crate::{euro, fristen, vortrag};

fn err(code: Code, en: impl Into<String>, de: impl Into<String>) -> Error {
    Error::new(code, en).de(de)
}

use decuma_commands::internal;

fn actor(ctx: &Ctx) -> Value {
    serde_json::to_value(&ctx.actor).unwrap_or(Value::Null)
}

/// An amount in an English text: "EUR 1,379.10" (the German texts write "1.379,10 Euro").
fn eur_en(b: Betrag) -> String {
    decuma_commands::Sprache::En.eur(b)
}

fn tx(ctx: &Ctx, en: impl Into<String>, de: impl Into<String>) -> String {
    match ctx.sprache {
        decuma_commands::Sprache::De => de.into(),
        decuma_commands::Sprache::En => en.into(),
    }
}

/// A Wirtschaftsjahr with what its closing reads.
pub struct Jahr {
    pub jahr: i32,
    pub betrieb: Uuid,
    pub wj_monat: u32,
    pub beginn: NaiveDate,
    pub stichtag: NaiveDate,
    pub r: Regeln,
    pub plan: Plan,
    pub grenzen: Grenzen,
}

impl Jahr {
    /// The Konto of this Kontenplan for an SKR04 Konto of the rule data.
    fn k(&self, skr04: &str) -> Result<String, Error> {
        self.plan.konto_der_regel(skr04)
    }
}

/// Loads a Wirtschaftsjahr; refused without rule data. `abschluss`: only a Kapitalgesellschaft
/// that keeps a balance sheet (the Jahresabschluss of sole traders and partnerships has no kb
/// document yet).
pub async fn jahr_laden(ctx: &mut Ctx, jahr: i32, abschluss: bool) -> Result<Jahr, Error> {
    if !(2000..=2100).contains(&jahr) {
        return Err(err(Code::Validation, "jahr is a year", "jahr ist ein Jahr."));
    }
    let betrieb = decuma_buchhaltung::betrieb(ctx, None).await?;
    let probe = NaiveDate::from_ymd_opt(jahr, 6, 30).expect("date");
    let wj_monat = sperre::wj_monat(ctx, probe).await?;
    let stichtag = afa::stichtag(jahr, wj_monat);
    let beginn = afa::beginn(jahr, wj_monat);
    // A year before the first rule data of the year-end was closed outside Decuma: its books come
    // in as the opening values of the next year.
    let erstes: Option<NaiveDate> = sqlx::query_scalar(
        "select min(gueltig_ab) from regelwerk_version where art = 'abschluss' and kennung = 'jahresabschluss'",
    )
    .fetch_one(ctx.db())
    .await?;
    if let Some(e) = erstes.filter(|e| stichtag < *e) {
        let ab = afa::wj_jahr(e, wj_monat);
        return Err(err(
            Code::Conflict,
            format!("Decuma keeps the books from {ab}; the Jahresabschluss {jahr} is made outside Decuma"),
            format!("Decuma führt die Bücher ab {ab}. Den Jahresabschluss {jahr} erstellst du außerhalb von Decuma."),
        )
        .next(format!("Enter the opening values for {ab}: the balances of the closing balance sheet {jahr} in one Buchung on the first day of {ab} against the Vortragskonto."))
        .next_de(format!("Eröffnungswerte für {ab} eintragen: die Salden der Schlussbilanz {jahr} in einer Buchung zum ersten Tag von {ab} gegen das Vortragskonto.")));
    }
    if abschluss {
        decuma_auswertung::mit_bilanz(ctx, stichtag).await?;
        let art: String = sqlx::query_scalar("select mandantenart from mandant")
            .fetch_one(ctx.db())
            .await?;
        if art != "juristische_person" {
            return Err(err(
                Code::NotAllowed,
                "the Jahresabschluss is built for a Kapitalgesellschaft; for a sole trader or a partnership the layout of the equity differs",
                "Den Jahresabschluss baut Decuma für eine Kapitalgesellschaft; bei Einzelunternehmen und Personengesellschaft ist das Eigenkapital anders gegliedert.",
            )
            .next("Use the Bilanz and GuV of the Auswertungen, and prepare the Jahresabschluss outside Decuma.")
            .next_de("Nutze Bilanz und GuV der Auswertungen und erstelle den Jahresabschluss außerhalb von Decuma."));
        }
    }
    let r = Regeln::laden(ctx, jahr, beginn, stichtag).await?;
    let plan = journal::plan(ctx, betrieb, stichtag, true).await?;
    let g = decuma_buchhaltung::regeln::version(ctx, "grenze", "gwg", stichtag)
        .await
        .map_err(|_| crate::regeln::ohne_regeln(jahr, "gwg"))?;
    let wert = |s: &str, f: &str| {
        g.inhalt
            .iter()
            .find(|e| e["schluessel"] == s)
            .and_then(|e| e[f].as_str())
            .map(str::to_string)
    };
    let zahl = |s: &str| wert(s, "betrag").and_then(|x| x.parse().ok()).unwrap_or_default();
    let grenzen = Grenzen {
        aufwand: zahl("aufwand"),
        gwg: zahl("gwg"),
        sammelposten: zahl("sammelposten"),
        rundung: wert("rundung_fuenftel", "wert")
            .and_then(|x| Rundung::aus(&x))
            .unwrap_or(Rundung::Kaufmaennisch),
    };
    Ok(Jahr {
        jahr,
        betrieb,
        wj_monat,
        beginn,
        stichtag,
        r,
        plan,
        grenzen,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AbschlussJahrPayload")]
#[serde(deny_unknown_fields)]
pub struct JahrPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
}

// ---------- Anlagenverzeichnis ----------

/// An Anlage with its record id and current state.
#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct AnlageZeile {
    #[serde(rename = "asset_id", alias = "anlage_id")]
    pub anlage_id: Uuid,
    pub buchung_id: Uuid,
    #[serde(flatten)]
    pub anlage: Anlage,
    /// The kind of the rule data abschluss anlagearten, if given.
    #[serde(rename = "kind")]
    pub art: Option<String>,
    #[serde(rename = "category")]
    pub kategorie: Option<String>,
    #[serde(rename = "origin")]
    pub herkunft: Option<Herkunft>,
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
    pub erloes: Option<Betrag>,
    /// The AfA-Plan: year, amount, book value, state (gebucht, vorgeschlagen, geplant).
    pub plan: Vec<PlanZeile>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct PlanZeile {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub afa: Betrag,
    pub buchwert: Betrag,
    #[serde(rename = "state")]
    pub zustand: String,
}

type AnlageRow = (
    Uuid,
    Uuid,
    String,
    String,
    String,
    Betrag,
    NaiveDate,
    Option<String>,
    Option<i32>,
    Option<String>,
    Option<String>,
    bool,
    Option<String>,
    Option<Betrag>,
);

pub async fn anlagen(ctx: &mut Ctx, betrieb: Uuid) -> Result<Vec<AnlageZeile>, Error> {
    let rows: Vec<AnlageRow> = sqlx::query_as(
        "select id, buchung_id, konto, bezeichnung, behandlung, anschaffungskosten, lieferung, kategorie, jahre,
                herkunft, begruendung, voll_im_ersten_jahr, art, satz from anlage where betrieb_id = $1 order by lieferung, angelegt_am",
    )
    .bind(betrieb)
    .fetch_all(ctx.db())
    .await?;
    let mut out = vec![];
    let arten = anlagearten(ctx).await?;
    let plan = decuma_buchhaltung::journal::plan(ctx, betrieb, ctx.heute(), false)
        .await
        .ok();
    for (id, buchung, konto, bez, beh, ak, lief, kat, jahre, herkunft, grund, voll, art, satz) in rows {
        #[allow(clippy::type_complexity)]
        let aend: Vec<(String, Option<i32>, Option<String>, Option<String>, Option<NaiveDate>, Option<Betrag>, Option<String>, Option<Betrag>, Option<String>)> =
            sqlx::query_as(
                "select art, jahre, herkunft, begruendung, coalesce(abgang, fertig_am), erloes, coalesce(zeitanteil, konto), satz, art_neu from anlage_aenderung where anlage_id = $1 order by erfasst_am, nr",
            )
            .bind(id)
            .fetch_all(ctx.db())
            .await?;
        let mut a = AnlageZeile {
            anlage_id: id,
            buchung_id: buchung,
            anlage: Anlage {
                bezeichnung: bez,
                konto,
                behandlung: beh,
                anschaffungskosten: ak,
                lieferung: lief,
                jahre: jahre.map(|j| j as u32),
                voll_im_ersten_jahr: voll,
                abgang: None,
                zeitanteil: None,
                satz,
                afa_konto: art
                    .as_deref()
                    .and_then(|a| arten.iter().find(|x| x.schluessel == a))
                    .and_then(|a| a.afa_konto.as_deref())
                    .and_then(|k| plan.as_ref()?.konto_der_regel(k).ok()),
                ..Default::default()
            },
            art,
            kategorie: kat,
            herkunft: herkunft.and_then(|h| serde_json::from_value(Value::String(h)).ok()),
            begruendung: grund,
            erloes: None,
            plan: vec![],
        };
        for (art, j, h, g, ab, erl, z, satz_neu, art_neu) in aend {
            if art == "nutzungsdauer" {
                a.anlage.jahre = j.map(|j| j as u32);
                a.herkunft = h.and_then(|h| serde_json::from_value(Value::String(h)).ok());
                a.begruendung = g;
            } else if art == "fertigstellung" {
                // Completed from an Anlage im Bau: the Konto of its kind from the day of completion.
                let (Some(fertig), Some(neu)) = (ab, z) else { continue };
                a.anlage.im_bau = Some(verzeichnis::ImBau {
                    konto: std::mem::replace(&mut a.anlage.konto, neu),
                    zugang: a.anlage.lieferung,
                });
                a.anlage.lieferung = fertig;
                a.anlage.jahre = j.map(|j| j as u32);
                a.anlage.satz = satz_neu;
                // The Abschreibung of the kind completed into (a building's own Konto).
                if let Some(k) = art_neu
                    .as_deref()
                    .and_then(|n| arten.iter().find(|x| x.schluessel == n))
                    .and_then(|x| x.afa_konto.as_deref())
                    .and_then(|k| plan.as_ref()?.konto_der_regel(k).ok())
                {
                    a.anlage.afa_konto = Some(k);
                }
                a.herkunft = h.and_then(|h| serde_json::from_value(Value::String(h)).ok());
                a.begruendung = g;
            } else {
                a.anlage.abgang = ab;
                a.erloes = erl;
                a.anlage.zeitanteil = z.and_then(|z| afa::Zeitanteil::aus(&z));
            }
        }
        let n: Vec<(NaiveDate, Betrag, i32)> =
            sqlx::query_as("select datum, betrag, restnutzungsdauer from anlage_nachtrag where anlage_id = $1 order by datum, erfasst_am")
                .bind(id)
                .fetch_all(ctx.db())
                .await?;
        a.anlage.nachtraege = n
            .into_iter()
            .map(|(datum, betrag, r)| afa::Nachtrag {
                datum,
                betrag,
                restnutzungsdauer: r as u32,
            })
            .collect();
        out.push(a);
    }
    Ok(out)
}

/// The kinds of assets of the rule data (abschluss anlagearten), valid today; none before 2026.
pub async fn anlagearten(ctx: &mut Ctx) -> Result<Vec<Anlageart>, Error> {
    Ok(decuma_buchhaltung::anlage::arten(&anlagearten_roh(ctx).await?))
}

/// The entries of the rule data abschluss anlagearten valid today (kinds and rates).
async fn anlagearten_roh(ctx: &mut Ctx) -> Result<Vec<Value>, Error> {
    let heute = ctx.heute();
    Ok(
        match decuma_buchhaltung::regeln::version(ctx, "abschluss", "anlagearten", heute).await {
            Ok(v) => v.inhalt,
            Err(_) => vec![],
        },
    )
}

/// The years whose Abschreibung of the Anlagenverzeichnis is posted (not reversed).
async fn afa_gebucht(ctx: &mut Ctx, betrieb: Uuid) -> Result<Vec<i32>, Error> {
    Ok(sqlx::query_scalar(
        "select distinct a.jahr from abschlussbuchung a where a.betrieb_id = $1 and a.schluessel in ('abschreibung', 'gwg', 'sammelposten')
           and not exists (select 1 from abschlussbuchung x where x.ersetzt = a.id)",
    )
    .bind(betrieb)
    .fetch_all(ctx.db())
    .await?)
}

fn plan_von(a: &Anlage, j: &Jahr, gebucht: &[i32]) -> Vec<PlanZeile> {
    let erstes = afa::wj_jahr(a.lieferung, j.wj_monat);
    let mut out = vec![];
    let mut bw = a.anschaffungskosten;
    for y in erstes..erstes + 60 {
        let x = a.afa(y, &j.r, j.wj_monat, j.grenzen.rundung);
        if x.is_zero() && y > erstes {
            break;
        }
        bw -= x;
        out.push(PlanZeile {
            jahr: y,
            afa: x,
            buchwert: bw,
            zustand: if gebucht.contains(&y) {
                "gebucht"
            } else if y == j.jahr {
                "vorgeschlagen"
            } else {
                "geplant"
            }
            .into(),
        });
        if bw.is_zero() || a.abgang.is_some_and(|t| afa::wj_jahr(t, j.wj_monat) == y) {
            break;
        }
    }
    out
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct OffenerKauf {
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub text: String,
    pub konto: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    /// The line of the purchase in its Buchung (asset.create `line`).
    pub line: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Verzeichnis {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub anlagen: Vec<AnlageZeile>,
    // Internal: Books 4 marks them on capture
    /// Purchases on Konten of the Anlagevermögen without an entry.
    pub offene_kaeufe: Vec<OffenerKauf>,
    pub anlagenspiegel: Vec<Spiegelzeile>,
    pub wahl_des_jahres: Option<String>,
    pub grenzen: Value,
    /// Over the assets delivered by the year (`lieferung` in it or before): cost, AfA of the year,
    /// book value at its end.
    pub totals: AssetTotals,
    /// The AfA of every year of the plans, summed over the assets.
    pub afa_by_year: Vec<YearAfa>,
}

#[derive(Default, Serialize, schemars::JsonSchema)]
pub struct AssetTotals {
    pub acquisition_cost: Betrag,
    pub afa: Betrag,
    pub book_value: Betrag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct YearAfa {
    pub year: i32,
    pub afa: Betrag,
}

/// The totals of the register for `jahr`: an asset's plan row of the year, its cost before the
/// plan begins, zero after the plan ends.
fn totals(alle: &[AnlageZeile], jahr: i32) -> (AssetTotals, Vec<YearAfa>) {
    let mut t = AssetTotals::default();
    for a in alle.iter().filter(|a| a.anlage.lieferung.year() <= jahr) {
        let zeile = a.plan.iter().find(|p| p.jahr == jahr);
        t.acquisition_cost += a.anlage.anschaffungskosten;
        t.afa += zeile.map_or(Betrag::ZERO, |p| p.afa);
        t.book_value += match (zeile, a.plan.first()) {
            (Some(p), _) => p.buchwert,
            (None, Some(erste)) if jahr < erste.jahr => a.anlage.anschaffungskosten,
            _ => Betrag::ZERO,
        };
    }
    let mut je_jahr: BTreeMap<i32, Betrag> = BTreeMap::new();
    for p in alle.iter().flat_map(|a| &a.plan) {
        *je_jahr.entry(p.jahr).or_default() += p.afa;
    }
    let by_year = je_jahr.into_iter().map(|(year, afa)| YearAfa { year, afa }).collect();
    (t, by_year)
}

pub struct AnlageListe;

impl Command for AnlageListe {
    const NAME: &'static str = "asset.list";
    const DESCRIPTION: &'static str = "The Anlagenverzeichnis of a Wirtschaftsjahr: every Anlage with its AfA-Plan, the purchases on Konten of the Anlagevermögen without an entry, and the Anlagenspiegel per position (§ 284 Abs. 3 HGB).";
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = Verzeichnis;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Verzeichnis, Error> {
        let j = jahr_laden(ctx, p.jahr, false).await?;
        let mut v = verzeichnis_lesen(ctx, &j).await?;
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        v.offene_kaeufe.retain(|k| !verborgen.contains_key(&k.buchung_id));
        Ok(v)
    }
}

async fn wahl(ctx: &mut Ctx, j: &Jahr) -> Result<Option<Wahl>, Error> {
    let w: Option<String> = sqlx::query_scalar("select wahl from gwg_wahl where betrieb_id = $1 and jahr = $2")
        .bind(j.betrieb)
        .bind(j.jahr)
        .fetch_optional(ctx.db())
        .await?;
    Ok(w.and_then(|w| match w.as_str() {
        "sofortabzug" => Some(Wahl::Sofortabzug),
        "sammelposten" => Some(Wahl::Sammelposten),
        _ => None,
    }))
}

/// The setting of the Mandant whether a GWG written off at once also shows as an Abgang in the
/// Anlagenspiegel of its year (`master_data.set_from gwg_als_abgang`), for both Anlagenspiegel, the
/// one of § 284 Abs. 3 HGB and the one of the E-Bilanz; default no (kb anlagenverzeichnis-und-afa.md).
pub async fn gwg_als_abgang(ctx: &mut Ctx, stichtag: NaiveDate) -> Result<bool, Error> {
    let v: Option<Value> = sqlx::query_scalar(
        "select wert from stammdaten_stand where feld = 'gwg_als_abgang' and gueltig_ab <= $1 order by gueltig_ab desc, erfasst_am desc limit 1",
    )
    .bind(stichtag)
    .fetch_optional(ctx.db())
    .await?;
    Ok(v.and_then(|v| v.as_bool()) == Some(true))
}

async fn angabe(ctx: &mut Ctx, j: &Jahr, schluessel: &str) -> Result<Option<Value>, Error> {
    Ok(sqlx::query_scalar(
        "select wert from abschluss_angabe where betrieb_id = $1 and jahr = $2 and schluessel = $3 order by nr desc limit 1",
    )
    .bind(j.betrieb)
    .bind(j.jahr)
    .bind(schluessel)
    .fetch_optional(ctx.db())
    .await?)
}

async fn verzeichnis_lesen(ctx: &mut Ctx, j: &Jahr) -> Result<Verzeichnis, Error> {
    let gebucht = afa_gebucht(ctx, j.betrieb).await?;
    let mut alle = anlagen(ctx, j.betrieb).await?;
    for a in &mut alle {
        a.plan = plan_von(&a.anlage, j, &gebucht);
    }
    let anlagekonten: Vec<String> = j
        .plan
        .konten
        .values()
        .filter(|k| k.position.as_deref().is_some_and(|p| p.starts_with("aktiva.A.")))
        .map(|k| k.nummer.clone())
        .collect();
    let offene: Vec<(Uuid, i64, NaiveDate, String, String, Betrag, i32)> = sqlx::query_as(
        "select b.id, b.nummer, b.datum, b.text, l.konto, l.betrag, l.pos from buchung b join buchungszeile l on l.buchung_id = b.id
         where b.betrieb_id = $1 and l.konto = any($2) and l.seite = 'soll' and b.storno_von is null and b.datum <= $3
           and (l.rolle is null or l.rolle = 'basis')
           and not exists (select 1 from buchung s where s.storno_von = b.id)
           and not exists (select 1 from anlage a where a.buchung_id = b.id and a.konto = l.konto and (a.pos is null or a.pos = l.pos))
           and not exists (select 1 from anlage_nachtrag n where n.buchung_id = b.id)
           and not exists (select 1 from anlage_aenderung x where x.buchung_id = b.id)
         order by b.datum, b.nummer",
    )
    .bind(j.betrieb)
    .bind(&anlagekonten)
    .bind(j.stichtag)
    .fetch_all(ctx.db())
    .await?;
    let mut positionen: BTreeMap<String, Vec<Anlage>> = BTreeMap::new();
    for t in alle.iter().flat_map(|a| a.anlage.teile()) {
        let pos = j
            .plan
            .konten
            .get(&t.konto)
            .and_then(|k| k.position.clone())
            .unwrap_or_default();
        positionen.entry(pos).or_default().push(t);
    }
    let gwg = gwg_als_abgang(ctx, j.stichtag).await?;
    let spiegel: Vec<Spiegelzeile> = positionen
        .iter()
        .map(|(p, a)| verzeichnis::spiegel(p, a, j.jahr, &j.r, j.wj_monat, j.grenzen.rundung, gwg))
        .collect();
    let w = wahl(ctx, j).await?;
    let (totals, afa_by_year) = totals(&alle, j.jahr);
    Ok(Verzeichnis {
        totals,
        afa_by_year,
        jahr: j.jahr,
        anlagen: alle,
        offene_kaeufe: offene
            .into_iter()
            .map(|(buchung_id, nummer, datum, text, konto, betrag, line)| OffenerKauf {
                buchung_id,
                nummer,
                datum,
                text,
                konto,
                betrag,
                line,
            })
            .collect(),
        anlagenspiegel: spiegel,
        wahl_des_jahres: w.map(|w| format!("{w:?}").to_lowercase()),
        grenzen: json!({ "aufwand": j.grenzen.aufwand, "gwg": j.grenzen.gwg, "sammelposten": j.grenzen.sammelposten }),
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnlageNeu {
    /// The Buchung of the purchase: cost, Konto and Beleg come from it.
    pub buchung_id: Uuid,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    /// The day of delivery (R 7.4 Abs. 1 EStR), not the day of the invoice.
    pub lieferung: NaiveDate,
    /// computerhardware, software, pkw, ... (the proposals of the rule data), or none.
    #[serde(default)]
    #[serde(rename = "category")]
    pub kategorie: Option<String>,
    /// Usable on its own (§ 6 Abs. 2 Satz 2 EStG): the person's answer, asked up to the pool limit.
    #[serde(default)]
    pub selbstaendig_nutzbar: Option<bool>,
    /// Sofortabzug or Sammelposten for the year: given once, it holds for every asset of the year.
    #[serde(default)]
    pub wahl_des_jahres: Option<String>,
    /// The useful life when it deviates from the proposal or none exists (with herkunft and reason).
    #[serde(default)]
    #[serde(rename = "years")]
    pub jahre: Option<u32>,
    #[serde(default)]
    #[serde(rename = "origin")]
    pub herkunft: Option<Herkunft>,
    #[serde(default)]
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
    /// Computerhardware and Software with one year: the whole amount in the first year.
    #[serde(default)]
    pub voll_im_ersten_jahr: bool,
    /// The kind of the rule data abschluss anlagearten (asset.kinds); else the kind of the Konto
    /// of the purchase where only one kind has it.
    #[serde(default)]
    #[serde(rename = "kind")]
    pub art: Option<String>,
    /// The Konto of the line of the Buchung (Grund und Boden and Gebäude of one purchase are two
    /// entries); default: the first line on an Anlagekonto.
    #[serde(default)]
    pub konto: Option<String>,
    /// The purchase line (offene_kaeufe `line`) when the Buchung holds several.
    #[serde(default)]
    pub line: Option<i32>,
    /// Line without a rate: the tax the invoice shows.
    #[serde(default)]
    pub invoice_tax: Option<Betrag>,
    /// A building: what decides its rate (§ 7 Abs. 4 Satz 1 EStG).
    #[serde(default)]
    pub gebaeude: Option<GebaeudeAngabe>,
    /// How the year of acquisition of a building is counted: volle_monate_mit_anschaffungsmonat
    /// (the person's answer to the proposal).
    #[serde(default)]
    pub erstes_jahr: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GebaeudeAngabe {
    /// Used for living (Wohnzwecke).
    pub wohnzwecke: bool,
    /// The day the Bauantrag was filed (a building not used for living).
    #[serde(default)]
    pub bauantrag: Option<NaiveDate>,
    /// The day of completion.
    #[serde(default)]
    pub fertigstellung: Option<NaiveDate>,
    /// The building stands on land the business holds already (or an Erbbaurecht): no share of
    /// Grund und Boden in this purchase.
    #[serde(default)]
    pub ohne_grund_und_boden: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AnlageAngelegt {
    #[serde(rename = "asset_id", alias = "anlage_id")]
    pub anlage_id: Uuid,
    #[serde(rename = "treatment", alias = "behandlung")]
    pub behandlung: String,
    #[serde(rename = "acquisition_cost", alias = "anschaffungskosten")]
    pub anschaffungskosten: Betrag,
    #[serde(rename = "years")]
    pub jahre: Option<u32>,
    #[serde(rename = "origin")]
    pub herkunft: Option<Herkunft>,
}

fn frage_fehler(ctx: &Ctx, f: Frage, j: &Jahr) -> Error {
    let _ = ctx;
    match f {
        Frage::WahlDesJahres => err(
            Code::Validation,
            format!("for {} it is not chosen yet whether assets above {} up to {} euro are written off at once or go into a Sammelposten; the choice holds for every asset of the year", j.jahr, j.grenzen.aufwand, j.grenzen.sammelposten),
            format!("Für {} ist noch nicht gewählt, ob Wirtschaftsgüter über {} bis {} Euro sofort abgeschrieben oder in einen Sammelposten eingestellt werden; die Wahl gilt für alle Wirtschaftsgüter des Jahres.", j.jahr, euro(j.grenzen.aufwand), euro(j.grenzen.sammelposten)),
        )
        .next("Give wahl_des_jahres: sofortabzug or sammelposten.")
        .next_de("Wahl des Jahres angeben: Sofortabzug oder Sammelposten"),
        Frage::SelbstaendigNutzbar => err(
            Code::Validation,
            "say whether the asset can be used on its own; if not, it is written off together with the asset it belongs to",
            "Sag, ob das Wirtschaftsgut selbständig nutzbar ist; wenn nicht, wird es zusammen mit der Anlage abgeschrieben, zu der es gehört.",
        )
        .next("Give selbstaendig_nutzbar: true or false.")
        .next_de("Angeben, ob es selbständig nutzbar ist"),
        Frage::WahlFestgelegt { wahl } => err(
            Code::Conflict,
            format!("the year {} already has the choice {wahl}; it holds for every asset of the year", j.jahr),
            format!("Für {} ist schon {wahl} gewählt; die Wahl gilt für alle Wirtschaftsgüter des Jahres.", j.jahr),
        )
        .next("Create the entry with the choice of the year.")
        .next_de("Eintrag mit der Wahl des Jahres anlegen"),
        Frage::Nutzungsdauer => err(
            Code::Validation,
            "give the useful life in years with its origin and a reason (eigene Schätzung)",
            "Gib die Nutzungsdauer in Jahren mit Herkunft und Begründung an (eigene Schätzung).",
        )
        .next("Give jahre, herkunft eigene_schaetzung and begruendung.")
        .next_de("Jahre, Herkunft und Begründung angeben"),
    }
}

pub struct AnlageAnlegen;

impl Command for AnlageAnlegen {
    const NAME: &'static str = "asset.create";
    const DESCRIPTION: &'static str = "Create the entry of an Anlage from the Buchung of its purchase (cost, Konto and Beleg from the Buchung): treatment by the limits and the choice of the year, useful life with its origin.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AnlageNeu;
    type Output = AnlageAngelegt;
    async fn handle(p: AnlageNeu, ctx: &mut Ctx) -> Result<AnlageAngelegt, Error> {
        let zeile: Option<bool> = sqlx::query_scalar(
            "select b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id) from buchung b where b.id = $1",
        )
        .bind(p.buchung_id)
        .fetch_optional(ctx.db())
        .await?;
        let Some(gueltig) = zeile else {
            return Err(err(Code::NotFound, "no such Buchung", "Diese Buchung gibt es nicht.")
                .next("Create the entry from the Buchung of the purchase (asset.list, offene_kaeufe).")
                .next_de("Eintrag aus der Buchung des Kaufs anlegen"));
        };
        let jahr = sperre::wj_jahr(p.lieferung, sperre::wj_monat(ctx, p.lieferung).await?);
        let j = jahr_laden(ctx, jahr, false).await?;
        // Every Soll line of the Buchung in its order: one purchase line is one Wirtschaftsgut
        // with its own entry (§ 6 Abs. 2 Satz 1 EStG: the limits per asset).
        // pos, Konto, amount, role, Steuerschlüssel
        type Linie = (i32, String, Betrag, Option<String>, Option<String>);
        let zeilen: Vec<Linie> = sqlx::query_as(
            "select l.pos, l.konto, l.betrag, l.rolle, l.steuerschluessel from buchungszeile l where l.buchung_id = $1 and l.seite = 'soll' order by l.pos",
        )
        .bind(p.buchung_id)
        .fetch_all(ctx.db())
        .await?;
        let anlagekonto = |k: &str| {
            j.plan
                .konten
                .get(k)
                .and_then(|k| k.position.as_deref())
                .is_some_and(|x| x.starts_with("aktiva.A."))
        };
        let kaeufe: Vec<usize> = (0..zeilen.len())
            .filter(|&i| {
                let z = &zeilen[i];
                anlagekonto(&z.1)
                    && decuma_buchhaltung::anlage::kauf(z.3.as_deref())
                    && p.konto.as_ref().is_none_or(|k| *k == z.1)
                    && p.line.is_none_or(|l| l == z.0)
            })
            .collect();
        // The purchase lines of the Buchung, for the next step: line (Konto, amount).
        let kaufliste = |welche: &[usize], de: bool| {
            welche
                .iter()
                .map(|&i| {
                    let betrag = if de {
                        crate::euro(zeilen[i].2)
                    } else {
                        zeilen[i].2.to_string()
                    };
                    format!("{} (Konto {}, {betrag})", zeilen[i].0, zeilen[i].1)
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        // A line that is no purchase line (a tax line, another Konto): say so and name the purchases.
        if let Some(l) = p.line
            && kaeufe.is_empty()
            && gueltig
        {
            let alle: Vec<usize> = (0..zeilen.len())
                .filter(|&i| anlagekonto(&zeilen[i].1) && decuma_buchhaltung::anlage::kauf(zeilen[i].3.as_deref()))
                .collect();
            if !alle.is_empty() {
                return Err(err(
                    Code::Validation,
                    format!("line {l} is no purchase line of this Buchung on a Konto of the Anlagevermögen"),
                    format!(
                        "Zeile {l} ist keine Zeile eines Kaufs dieser Buchung auf einem Konto des Anlagevermögens."
                    ),
                )
                .next(format!("Give line, one of: {}", kaufliste(&alle, false)))
                .next_de(format!("Zeile angeben, eine von: {}", kaufliste(&alle, true))));
            }
        }
        if kaeufe.is_empty() || !gueltig {
            return Err(err(
                Code::Validation,
                "this Buchung has no line on a Konto of the Anlagevermögen; an Anlage is created only from the Buchung of its purchase",
                "Diese Buchung hat keine Zeile auf einem Konto des Anlagevermögens; eine Anlage entsteht nur aus der Buchung ihres Kaufs.",
            )
            .next("Choose a purchase from offene_kaeufe of asset.list.")
            .next_de("Wähle einen Kauf aus der Liste der Käufe ohne Eintrag"));
        }
        // An entry of an earlier version names no line: it holds its Konto of the Buchung.
        let eingetragen: Vec<(String, Option<i32>)> =
            sqlx::query_as("select konto, pos from anlage where buchung_id = $1")
                .bind(p.buchung_id)
                .fetch_all(ctx.db())
                .await?;
        let offen: Vec<usize> = kaeufe
            .into_iter()
            .filter(|&i| {
                !eingetragen
                    .iter()
                    .any(|(k, l)| *k == zeilen[i].1 && l.is_none_or(|l| l == zeilen[i].0))
            })
            .collect();
        let i = match offen[..] {
            [] => {
                return Err(err(
                    Code::Conflict,
                    "this purchase already has an entry",
                    "Für diesen Kauf gibt es schon einen Eintrag.",
                )
                .next("Open the entry in the Anlagenverzeichnis.")
                .next_de("Eintrag im Anlagenverzeichnis öffnen"));
            }
            [i] => i,
            _ => {
                return Err(err(
                    Code::Validation,
                    "this Buchung holds several purchases on Konten of the Anlagevermögen; each is its own entry",
                    "Diese Buchung enthält mehrere Käufe auf Konten des Anlagevermögens; jeder ist ein eigener Eintrag.",
                )
                .next(format!("Give line, one of: {}", kaufliste(&offen, false)))
                .next_de(format!("Zeile angeben, eine von: {}", kaufliste(&offen, true))));
            }
        };
        let (zeile, konto) = (zeilen[i].0, zeilen[i].1.clone());
        if p.bezeichnung.trim().is_empty() {
            return Err(err(
                Code::Validation,
                "give the Anlage a description",
                "Gib der Anlage eine Bezeichnung.",
            ));
        }
        // What the capture of the purchase recorded about the asset (its kind, the useful life the
        // person chose, the tax the invoice shows and the amount of its row) fills what the call
        // leaves out: asked once, not again (fix41).
        // kind, useful life, tax shown, amount of the row
        type Erfasst = (Option<String>, Option<i64>, Option<Betrag>, Option<Betrag>);
        let erfasst: Vec<Erfasst> = sqlx::query_as(
            "select z->'wirtschaftsgut'->>'kind', (z->'wirtschaftsgut'->>'useful_life_years')::bigint,
                    (z->'wirtschaftsgut'->>'invoice_tax')::numeric, coalesce(z->>'netto', z->>'brutto')::numeric
               from buchung b, jsonb_array_elements(b.erfassung->'belegdaten'->'rows') z
              where b.id = $1 and z ? 'wirtschaftsgut' and z->'wirtschaftsgut' <> 'null'::jsonb",
        )
        .bind(p.buchung_id)
        .fetch_all(ctx.db())
        .await?;
        // The Anschaffungskosten: the line with the Vorsteuer that is not deductible booked with it
        // (§ 9b Abs. 1 EStG); the limits on the Nettowert without it.
        let kosten = decuma_buchhaltung::anlage::kosten_der_zeile(
            &zeilen
                .iter()
                .map(|z| (z.1.clone(), z.2, z.3.clone()))
                .collect::<Vec<_>>(),
            i,
        );
        let ak = kosten.anschaffungskosten;
        let mut p = p;
        if let [(kind, years, _, _)] = &erfasst[..] {
            p.art = p.art.or(kind.clone());
            if p.jahre.is_none()
                && let Some(n) = years.and_then(|n| u32::try_from(n).ok())
            {
                p.jahre = Some(n);
                p.begruendung = p.begruendung.or(Some("Bei der Erfassung des Kaufs gewählt".into()));
            }
        }
        let art = art_der_anlage(ctx, &j, p.art.as_deref(), &konto).await?;
        // A line without a rate holds the tax the invoice shows (R 9b Abs. 2 Satz 1 und 2 EStR): given,
        // or recorded by the capture for every row of this amount alike; unknown and deciding, asked.
        let satz = zeilen[i]
            .4
            .as_deref()
            .and_then(|k| j.plan.regel(k).ok())
            .and_then(|r| r.satz);
        let kosten = match (satz, p.invoice_tax) {
            (Some(_), Some(_)) => {
                return Err(err(
                    Code::Validation,
                    "invoice_tax is for a line without a rate; this line has its tax",
                    "Die ausgewiesene Steuer gibt es nur bei einer Zeile ohne Steuersatz; diese Zeile hat ihre Steuer.",
                ));
            }
            (Some(_), None) => kosten,
            (None, gegeben) => {
                let mut erfasst_steuer = erfasst.iter().filter(|e| e.3 == Some(zeilen[i].2)).map(|e| e.2);
                let erfasst_steuer = erfasst_steuer
                    .next()
                    .filter(|s| erfasst_steuer.all(|x| x == *s))
                    .flatten();
                decuma_buchhaltung::anlage::ohne_satz(
                    kosten,
                    gegeben.or(erfasst_steuer),
                    decuma_buchhaltung::anlage::hoechster_satz(&j.plan),
                    art.as_ref(),
                    &j.grenzen,
                )
                .map_err(|e| decuma_buchhaltung::anlage::steuerangabe_fehler(None, "invoice_tax", e))?
            }
        };
        // Land, buildings, Anlagen im Bau and Finanzanlagen follow their kind (no useful life, a
        // rate, the split): on a Konto of no kind nothing is created.
        let pos = j
            .plan
            .konten
            .get(&konto)
            .and_then(|k| k.position.clone())
            .unwrap_or_default();
        if art.is_none()
            && ["aktiva.A.II.1", "aktiva.A.II.4", "aktiva.A.III"]
                .iter()
                .any(|x| pos.starts_with(x))
        {
            let liste: Vec<String> = anlagearten(ctx)
                .await?
                .iter()
                .filter(|a| a.afa != "linear")
                .map(|a| {
                    format!(
                        "{} ({})",
                        a.bezeichnung,
                        j.k(&a.konto).unwrap_or_else(|_| a.konto.clone())
                    )
                })
                .collect();
            return Err(err(
                Code::Validation,
                format!("Konto {konto} belongs to no kind of asset; land, buildings, Anlagen im Bau and Finanzanlagen are entered on the Konto of their kind"),
                format!("Konto {konto} gehört zu keiner Art eines Anlageguts; Grundstücke, Gebäude, Anlagen im Bau und Finanzanlagen werden auf dem Konto ihrer Art geführt."),
            )
            .next(format!("Rebook the purchase onto the Konto of its kind: {}", liste.join(", ")))
            .next_de(format!("Buche den Kauf auf das Konto seiner Art um: {}", liste.join(", "))));
        }
        let linien_konten: Vec<&str> = zeilen
            .iter()
            .filter(|z| anlagekonto(&z.1))
            .map(|z| z.1.as_str())
            .collect();
        let roh = anlagearten_roh(ctx).await?;
        let (satz, erstes_jahr) = gebaeude_pruefen(&j, &roh, &p, art.as_ref(), &linien_konten, ak)?;
        let mut w = wahl(ctx, &j).await?;
        let gewuenscht = p.wahl_des_jahres.as_deref().map(|x| match x {
            "sammelposten" => Wahl::Sammelposten,
            _ => Wahl::Sofortabzug,
        });
        let beh = match &art {
            // Not abnutzbar beweglich (land, buildings, Anlagen im Bau, Finanzanlagen, Software
            // above the GWG limit): always an Anlage of the Verzeichnis.
            Some(a)
                if decuma_buchhaltung::anlage::einordnen_art(a, kosten, Some(Wahl::Sofortabzug), &j.grenzen)
                    == Ok(Behandlung::Anlage)
                    && !a.beweglich =>
            {
                Behandlung::Anlage
            }
            _ => verzeichnis::behandeln(kosten, w, p.selbstaendig_nutzbar, gewuenscht, &j.grenzen).map_err(|f| {
                // Both answers open: ask them in one refusal, not one per call.
                if f == Frage::SelbstaendigNutzbar
                    && verzeichnis::behandeln(kosten, w, Some(true), gewuenscht, &j.grenzen) == Err(Frage::WahlDesJahres)
                {
                    let (a, b) = (frage_fehler(ctx, f, &j), frage_fehler(ctx, Frage::WahlDesJahres, &j));
                    let de = |e: &Error| e.message_de.clone().unwrap_or_default();
                    return err(Code::Validation, format!("{}; and {}", a.message, b.message), format!("{} Außerdem: {}", de(&a), de(&b)))
                        .next("Give selbstaendig_nutzbar (true or false) and wahl_des_jahres (sofortabzug or sammelposten).")
                        .next_de("Angeben, ob es selbständig nutzbar ist, und die Wahl des Jahres: Sofortabzug oder Sammelposten");
                }
                frage_fehler(ctx, f, &j)
            })?,
        };
        if matches!(beh, Behandlung::Gwg | Behandlung::Sammelposten) && w.is_none() {
            w = gewuenscht;
            sqlx::query(
                "insert into gwg_wahl (mandant_id, betrieb_id, jahr, wahl, erfasst_am) values ($1, $2, $3, $4, $5)",
            )
            .bind(ctx.target.id())
            .bind(j.betrieb)
            .bind(j.jahr)
            .bind(format!("{:?}", w.expect("chosen")).to_lowercase())
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
        let behandlung = match beh {
            Behandlung::Gwg => "gwg",
            Behandlung::Sammelposten => "sammelposten",
            Behandlung::Aufwand => {
                return Err(err(
                    Code::Validation,
                    format!(
                        "up to {} euro an asset is an expense of its kind and needs no entry",
                        j.grenzen.aufwand
                    ),
                    format!(
                        "Bis {} Euro ist ein Wirtschaftsgut sofort Aufwand und braucht keinen Eintrag.",
                        euro(j.grenzen.aufwand)
                    ),
                ));
            }
            Behandlung::Anlage => "anlage",
        };
        let ohne_nutzungsdauer = art.as_ref().is_some_and(|a| a.afa != "linear");
        let (jahre, herkunft) = if beh == Behandlung::Anlage && ohne_nutzungsdauer {
            (None, None)
        } else if beh == Behandlung::Anlage {
            let aus_art = art.as_ref().and_then(|a| {
                Some(afa::Vorschlag {
                    schluessel: a.schluessel.clone(),
                    bezeichnung: Some(a.bezeichnung.clone()),
                    jahre: a.jahre?,
                    herkunft: a.herkunft.clone()?,
                    fundstelle: a.fundstelle.clone().unwrap_or_default(),
                    voll_im_ersten_jahr_zulaessig: a.voll_im_ersten_jahr_zulaessig,
                })
            });
            let v = aus_art
                .as_ref()
                .or_else(|| p.kategorie.as_deref().and_then(|k| j.r.vorschlag(k)));
            let eingabe = p.jahre.map(|n| {
                (
                    n,
                    p.herkunft.unwrap_or(Herkunft::EigeneSchaetzung),
                    p.begruendung.as_deref().unwrap_or(""),
                )
            });
            let (n, h, weicht) = verzeichnis::nutzungsdauer(v, eingabe).map_err(|f| frage_fehler(ctx, f, &j))?;
            if weicht {
                ctx.warn(
                    "useful_life_differs",
                    &format!("The useful life of {n} years differs from the proposal; the reason is kept."),
                    &format!(
                        "Die Nutzungsdauer von {n} Jahren weicht vom Vorschlag ab; die Begründung wird aufbewahrt."
                    ),
                );
            }
            if p.voll_im_ersten_jahr && !(n == 1 && v.is_some_and(|v| v.voll_im_ersten_jahr_zulaessig)) {
                return Err(err(
                    Code::Validation,
                    "the whole amount in the first year is only for Computerhardware and Software with a useful life of one year",
                    "Die volle Abschreibung im ersten Jahr gibt es nur für Computerhardware und Software mit einem Jahr Nutzungsdauer.",
                ));
            }
            (Some(n), Some(h))
        } else {
            (None, None)
        };
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into anlage (mandant_id, id, betrieb_id, buchung_id, konto, bezeichnung, behandlung, anschaffungskosten, lieferung,
               kategorie, jahre, herkunft, begruendung, voll_im_ersten_jahr, angelegt_am, art, satz, erstes_jahr, pos)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(j.betrieb)
        .bind(p.buchung_id)
        .bind(&konto)
        .bind(p.bezeichnung.trim())
        .bind(behandlung)
        .bind(ak)
        .bind(p.lieferung)
        .bind(&p.kategorie)
        .bind(jahre.map(|n| n as i32))
        .bind(herkunft.map(|h| serde_json::to_value(h).unwrap().as_str().unwrap().to_string()))
        .bind(&p.begruendung)
        .bind(p.voll_im_ersten_jahr)
        .bind(ctx.now)
        .bind(art.as_ref().map(|a| a.schluessel.clone()))
        .bind(satz)
        .bind(erstes_jahr)
        .bind(zeile)
        .execute(ctx.db())
        .await?;
        Ok(AnlageAngelegt {
            anlage_id: id,
            behandlung: behandlung.into(),
            anschaffungskosten: ak,
            jahre,
            herkunft,
        })
    }
}

/// The kind of an Anlage: the one named (its Konto must be the Konto of the purchase, or for an
/// abnutzbar beweglich kind the GWG or Sammelposten Konto the capture books it on), else the only
/// kind whose Konto that is.
async fn art_der_anlage(ctx: &mut Ctx, j: &Jahr, art: Option<&str>, konto: &str) -> Result<Option<Anlageart>, Error> {
    let arten = anlagearten(ctx).await?;
    let konto_der = |a: &Anlageart| j.k(&a.konto).ok();
    let gwg_konto = [Behandlung::Gwg, Behandlung::Sammelposten]
        .iter()
        .filter_map(|b| b.konten())
        .any(|(k, _)| j.k(k).ok().as_deref() == Some(konto));
    match art {
        Some(s) => {
            let a = arten.iter().find(|a| a.schluessel == s).cloned().ok_or_else(|| {
                let liste: Vec<&str> = arten.iter().map(|a| a.schluessel.as_str()).collect();
                err(
                    Code::Validation,
                    format!("{s} is no kind of asset"),
                    format!("{s} ist keine Art eines Anlageguts."),
                )
                .next(format!("Use one of: {}", liste.join(", ")))
                .next_de(format!("Nimm eine von: {}", liste.join(", ")))
            })?;
            let gwg = gwg_konto && (a.beweglich || a.schluessel == "software");
            if konto_der(&a).as_deref() != Some(konto) && !gwg {
                let k = konto_der(&a).unwrap_or_else(|| a.konto.clone());
                return Err(err(
                    Code::Validation,
                    format!(
                        "the purchase is booked on Konto {konto}; an asset of the kind {} belongs on Konto {k}",
                        a.bezeichnung
                    ),
                    format!(
                        "Der Kauf ist auf Konto {konto} gebucht; ein Anlagegut der Art {} gehört auf Konto {k}.",
                        a.bezeichnung
                    ),
                )
                .next(format!(
                    "Rebook the purchase onto Konto {k} (Storno and new Buchung), then create the entry."
                ))
                .next_de(format!(
                    "Buche den Kauf auf Konto {k} um (Storno und neue Buchung), dann lege den Eintrag an."
                )));
            }
            Ok(Some(a))
        }
        None => {
            let passend: Vec<&Anlageart> = arten
                .iter()
                .filter(|a| konto_der(a).as_deref() == Some(konto))
                .collect();
            Ok((passend.len() == 1).then(|| passend[0].clone()))
        }
    }
}

/// A building: its rate (§ 7 Abs. 4 Satz 1 EStG) by the person's answers, the share of Grund und
/// Boden entered, and the counting of the year of acquisition confirmed (kb anlagenverzeichnis-und-
/// afa.md, "Grundstücke, Gebäude, Anlagen im Bau, Finanzanlagen"). Nothing for other kinds.
fn gebaeude_pruefen(
    j: &Jahr,
    eintraege: &[Value],
    p: &AnlageNeu,
    art: Option<&Anlageart>,
    linien: &[&str],
    ak: Betrag,
) -> Result<(Option<Betrag>, Option<String>), Error> {
    let Some(a) = art.filter(|a| a.afa == "gebaeude") else {
        return Ok((None, None));
    };
    let g = p.gebaeude.as_ref();
    let land = j.k("0235").ok();
    if verzeichnis::aufteilung_fehlt(linien, land.as_deref(), g.is_some_and(|g| g.ohne_grund_und_boden)) {
        return Err(err(
            Code::Validation,
            "Grund und Boden and the building are separate assets: without the split of the cost (contract, or the ratio of the market values) no Abschreibung can be computed",
            "Grund und Boden und Gebäude sind getrennte Wirtschaftsgüter: Ohne die Aufteilung der Anschaffungskosten (Kaufvertrag oder Verhältnis der Verkehrswerte) ist keine Abschreibung bestimmbar.",
        )
        .next(format!("Book the cost including Nebenkosten split onto Grund und Boden (Konto {}) and the building, then create both entries; or say that the purchase holds no Grund und Boden (gebaeude.ohne_grund_und_boden).", land.clone().unwrap_or_default()))
        .next_de(format!("Buche die Anschaffungskosten einschließlich Nebenkosten aufgeteilt auf Grund und Boden (Konto {}) und Gebäude und lege dann beide Einträge an, oder gib an, dass der Kauf keinen Grund und Boden enthält.", land.unwrap_or_default())));
    }
    let (satz, erstes) = gebaeude_satz(
        j,
        eintraege,
        a,
        g,
        g.and_then(|g| g.fertigstellung),
        p.lieferung,
        p.erstes_jahr.as_deref(),
        ak,
    )?;
    Ok((Some(satz), erstes))
}

/// The rate of a building (§ 7 Abs. 4 Satz 1 EStG) by the person's answers and the counting of its
/// first year, confirmed by the person (full months with the month of acquisition or completion).
#[allow(clippy::too_many_arguments)]
fn gebaeude_satz(
    j: &Jahr,
    eintraege: &[Value],
    a: &Anlageart,
    g: Option<&GebaeudeAngabe>,
    fertigstellung: Option<NaiveDate>,
    lieferung: NaiveDate,
    erstes_jahr: Option<&str>,
    ak: Betrag,
) -> Result<(Betrag, Option<String>), Error> {
    let wohnen = a.schluessel == "wohnbau" || g.is_some_and(|g| g.wohnzwecke);
    let satz =
        decuma_buchhaltung::anlage::gebaeude_satz(eintraege, wohnen, g.and_then(|g| g.bauantrag), fertigstellung)
            .map_err(|was| {
                let (en, de) = match was {
                    "bauantrag" => ("the day the Bauantrag was filed", "den Tag des Bauantrags"),
                    _ => (
                        "the day the building was completed",
                        "den Tag der Fertigstellung des Gebäudes",
                    ),
                };
                err(
                    Code::Validation,
                    format!("the rate of the building's Abschreibung depends on {en} (§ 7 Abs. 4 Satz 1 EStG)"),
                    format!("Der Satz der Gebäude-Abschreibung hängt von {de} ab (§ 7 Abs. 4 Satz 1 EStG)."),
                )
                .next(format!("Give gebaeude with {en}."))
                .next_de(format!("Gib {de} an."))
            })?;
    // The year of acquisition: full months with the month of acquisition, the person confirms.
    // Acquired in the first month of the Wirtschaftsjahr: the whole year counts, nothing to ask.
    let voll = (lieferung.month() + 12 - j.wj_monat).is_multiple_of(12);
    let erstes = match erstes_jahr {
        Some("volle_monate_mit_anschaffungsmonat") => Some("volle_monate_mit_anschaffungsmonat".to_string()),
        Some(x) => {
            return Err(err(
                Code::Validation,
                format!("{x} is no counting of the year of acquisition this product computes"),
                format!("{x} ist keine Rechenweise des Anschaffungsjahrs, die Decuma rechnet."),
            ));
        }
        None if voll => None,
        None => {
            let plan = afa::plan_voll(
                &Linear {
                    anschaffungskosten: ak,
                    lieferung,
                    jahre: 0,
                    voll_im_ersten_jahr: false,
                },
                Some(satz),
                &[],
                j.wj_monat,
                j.r.rundung,
            );
            let erste = plan.first().map(|x| x.afa).unwrap_or_default();
            return Err(err(
                Code::Validation,
                format!("how is the year of acquisition counted? Proposal: full months with the month of acquisition, {erste} for the first year"),
                format!("Wie wird das Anschaffungsjahr gerechnet? Vorschlag: volle Monate mit dem Monat der Anschaffung, {} Euro im ersten Jahr.", euro(erste)),
            )
            .next("Confirm with erstes_jahr volle_monate_mit_anschaffungsmonat.")
            .next_de("Bestätige den Vorschlag: volle Monate mit dem Monat der Anschaffung"));
        }
    };
    Ok((satz, erstes))
}

/// A Bankkonto in another currency at the Stichtag: its balance in that currency, and its euro
/// balance from the euro amounts of its lines and the conversions of earlier years (this year's
/// own conversion left out, so its proposal stays the same once posted).
async fn waehrung_salden(
    ctx: &mut Ctx,
    j: &Jahr,
    id: Uuid,
    konto: &str,
    anfang: Betrag,
    anfang_eur: Option<Betrag>,
) -> Result<(Betrag, Betrag), Error> {
    let (w, e): (Option<Betrag>, Option<Betrag>) = sqlx::query_as(
        "select sum(coalesce(betrag_waehrung, betrag)), sum(betrag) from bankumsatz where bankkonto_id = $1 and buchungstag <= $2",
    )
    .bind(id)
    .bind(j.stichtag)
    .fetch_one(ctx.db())
    .await?;
    let frueher = umrechnungen(ctx, j.betrieb, id, konto, j.beginn - chrono::Duration::days(1)).await?;
    Ok((
        anfang + w.unwrap_or_default(),
        anfang_eur.unwrap_or_default() + e.unwrap_or_default() + frueher,
    ))
}

/// The conversions at the Stichtag of a Bankkonto posted up to `bis`, on its Konto (Soll positive).
pub async fn umrechnungen(
    ctx: &mut Ctx,
    betrieb: Uuid,
    id: Uuid,
    konto: &str,
    bis: NaiveDate,
) -> Result<Betrag, Error> {
    Ok(sqlx::query_scalar(
        "select coalesce(sum(case when l.seite = 'soll' then l.betrag else -l.betrag end), 0)
           from buchungszeile l join buchung b on b.id = l.buchung_id
          where b.betrieb_id = $1 and l.konto = $2 and b.datum <= $3
            and (b.erfassung->>'abschlussbuchung' = $4
                 or b.storno_von in (select x.id from buchung x where x.erfassung->>'abschlussbuchung' = $4))",
    )
    .bind(betrieb)
    .bind(konto)
    .bind(bis)
    .bind(format!("waehrung_{id}"))
    .fetch_one(ctx.db())
    .await?)
}

async fn eine_anlage(ctx: &mut Ctx, id: Uuid) -> Result<(AnlageZeile, Jahr), Error> {
    let betrieb = decuma_buchhaltung::betrieb(ctx, None).await?;
    let a = anlagen(ctx, betrieb)
        .await?
        .into_iter()
        .find(|a| a.anlage_id == id)
        .ok_or_else(|| err(Code::NotFound, "no such Anlage", "Diese Anlage gibt es nicht."))?;
    let heute = ctx.heute();
    let m = sperre::wj_monat(ctx, heute).await?;
    let j = jahr_laden(ctx, afa::wj_jahr(heute, m), false).await?;
    Ok((a, j))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NutzungsdauerAendern {
    #[serde(rename = "asset_id", alias = "anlage_id")]
    pub anlage_id: Uuid,
    #[serde(rename = "years")]
    pub jahre: u32,
    #[serde(rename = "origin")]
    pub herkunft: Herkunft,
    #[serde(rename = "rationale")]
    pub begruendung: String,
}

pub struct AnlageNutzungsdauerAendern;

impl Command for AnlageNutzungsdauerAendern {
    const NAME: &'static str = "asset.update_useful_life";
    const DESCRIPTION: &'static str = "Change the useful life of an Anlage with origin and a reason, while no Abschreibung of it is posted; the proposal of the workbook follows.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = NutzungsdauerAendern;
    type Output = AnlageZeile;
    async fn handle(p: NutzungsdauerAendern, ctx: &mut Ctx) -> Result<AnlageZeile, Error> {
        let (a, j) = eine_anlage(ctx, p.anlage_id).await?;
        if a.anlage.behandlung != "anlage" {
            return Err(err(
                Code::Validation,
                "a GWG or a Sammelposten has no useful life",
                "Ein GWG oder Sammelposten hat keine Nutzungsdauer.",
            ));
        }
        if p.jahre == 0 || p.begruendung.trim().is_empty() {
            return Err(err(
                Code::Validation,
                "give the years and a reason",
                "Gib die Jahre und eine Begründung an.",
            ));
        }
        let erstes = afa::wj_jahr(a.anlage.lieferung, j.wj_monat);
        if afa_gebucht(ctx, j.betrieb).await?.iter().any(|y| *y >= erstes) {
            return Err(err(
                Code::Conflict,
                "an Abschreibung of this asset is posted; its useful life is not changed afterwards",
                "Eine Abschreibung dieser Anlage ist gebucht; die Nutzungsdauer wird danach nicht mehr geändert.",
            )
            .next("Keep the useful life. Whether another one fits depends on your case; Decuma does not decide it. Record your view as a note.")
            .next_de("Behalte die Nutzungsdauer bei. Ob eine andere passt, hängt von deinem Fall ab. Decuma entscheidet das nicht. Halte deine Einschätzung als Notiz fest."));
        }
        sqlx::query(
            "insert into anlage_aenderung (mandant_id, id, anlage_id, art, jahre, herkunft, begruendung, erfasst_am, nr)
             values ($1, $2, $3, 'nutzungsdauer', $4, $5, $6, $7, (select coalesce(max(nr), 0) + 1 from anlage_aenderung where anlage_id = $3))",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(p.anlage_id)
        .bind(p.jahre as i32)
        .bind(serde_json::to_value(p.herkunft).unwrap().as_str().unwrap().to_string())
        .bind(p.begruendung.trim())
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        let (mut a, j) = eine_anlage(ctx, p.anlage_id).await?;
        a.plan = plan_von(&a.anlage, &j, &afa_gebucht(ctx, j.betrieb).await?);
        Ok(a)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AbgangPayload {
    #[serde(rename = "asset_id", alias = "anlage_id")]
    pub anlage_id: Uuid,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    /// Proceeds without Umsatzsteuer.
    pub erloes: Betrag,
    /// How the share of the year is counted: the person's own setting (monate_mit_abgangsmonat,
    /// monate_ohne_abgangsmonat, tage); asked without a preselected answer.
    #[serde(default)]
    pub zeitanteil: Option<afa::Zeitanteil>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AbgangErgebnis {
    #[serde(flatten)]
    pub abgang: verzeichnis::Abgang,
    #[serde(rename = "recorded")]
    pub erfasst: bool,
}

pub struct AnlageAbgangErfassen;

impl Command for AnlageAbgangErfassen {
    const NAME: &'static str = "asset.record_disposal";
    const DESCRIPTION: &'static str = "Record the Abgang of an Anlage with day and proceeds: the Abschreibung up to it is offered for confirmation, the remaining book value computed. The Buchung of the Abgang is made by hand.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AbgangPayload;
    type Output = AbgangErgebnis;
    async fn handle(p: AbgangPayload, ctx: &mut Ctx) -> Result<AbgangErgebnis, Error> {
        let (a, j) = eine_anlage(ctx, p.anlage_id).await?;
        if a.anlage.abgang.is_some() {
            return Err(err(
                Code::Conflict,
                "the Abgang of this asset is recorded",
                "Der Abgang dieser Anlage ist erfasst.",
            ));
        }
        if p.datum < a.anlage.lieferung || p.erloes < Betrag::ZERO {
            return Err(err(
                Code::Validation,
                "the Abgang lies before the delivery or the proceeds are negative",
                "Der Abgang liegt vor der Lieferung oder der Erlös ist negativ.",
            ));
        }
        let (satz, n) = (a.anlage.satz, &a.anlage.nachtraege);
        let x = match a.anlage.linear() {
            Some(l) if a.anlage.behandlung == "anlage" => {
                verzeichnis::abgang(&l, satz, n, j.wj_monat, &j.r, p.datum, p.erloes, p.zeitanteil)
            }
            // Without planned Abschreibung (Grund und Boden, Finanzanlagen, Anlagen im Bau) the
            // book value is the cost (kb anlagenverzeichnis-und-afa.md, "Abgang eines Anlageguts").
            None if a.anlage.behandlung == "anlage" => verzeichnis::Abgang {
                afa: Some(Betrag::ZERO),
                restbuchwert: Some(a.anlage.ak_bis(afa::wj_jahr(p.datum, j.wj_monat), j.wj_monat)),
                ertrag: p.erloes,
                frage: false,
            },
            _ => verzeichnis::Abgang {
                afa: Some(Betrag::ZERO),
                restbuchwert: Some(Betrag::ZERO),
                ertrag: p.erloes,
                frage: false,
            },
        };
        if x.frage {
            let k: Vec<String> = a
                .anlage
                .linear()
                .map(|l| verzeichnis::abgang_kandidaten(&l, satz, n, j.wj_monat, &j.r, p.datum))
                .unwrap_or_default()
                .iter()
                .map(|(z, b)| {
                    format!(
                        "{}: {}",
                        serde_json::to_value(z).unwrap().as_str().unwrap_or_default(),
                        euro(*b)
                    )
                })
                .collect();
            return Err(err(
                Code::Validation,
                format!(
                    "say how the Abschreibung of the year up to the Abgang is counted: {}",
                    k.join(", ")
                ),
                format!(
                    "Sag, wie die Abschreibung des Jahres bis zum Abgang gerechnet wird: {}",
                    k.join(", ")
                ),
            )
            .next("Give zeitanteil: monate_mit_abgangsmonat, monate_ohne_abgangsmonat or tage.")
            .next_de("Rechenweise angeben"));
        }
        sqlx::query(
            "insert into anlage_aenderung (mandant_id, id, anlage_id, art, abgang, erloes, afa_bestaetigt, zeitanteil, erfasst_am, nr)
             values ($1, $2, $3, 'abgang', $4, $5, $6, $7, $8, (select coalesce(max(nr), 0) + 1 from anlage_aenderung where anlage_id = $3))",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(p.anlage_id)
        .bind(p.datum)
        .bind(p.erloes)
        .bind(x.afa)
        .bind(p.zeitanteil.map(|z| serde_json::to_value(z).unwrap().as_str().unwrap().to_string()))
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        ctx.warn(
            "post_disposal_manually",
            "Book the Abgang itself by hand (proceeds, remaining book value, Umsatzsteuer); the workbook shows it until then.",
            "Buche den Abgang selbst von Hand (Erlös, Restbuchwert, Umsatzsteuer); die Arbeitsmappe zeigt ihn bis dahin.",
        );
        Ok(AbgangErgebnis {
            abgang: x,
            erfasst: true,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtenPayload {}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Anlagearten {
    /// The kinds with their Konten in the Kontenplan of the Betrieb.
    pub arten: Vec<Anlageart>,
}

pub struct AnlageArten;

impl Command for AnlageArten {
    const NAME: &'static str = "asset.kinds";
    const DESCRIPTION: &'static str = "The kinds of an asset a capture or an entry of the Anlagenverzeichnis names: Konto, Konto of the Abschreibung, how it is written off, the proposed useful life with its origin.";
    const KIND: Kind = Kind::Query;
    type Payload = ArtenPayload;
    type Output = Anlagearten;
    async fn handle(_: ArtenPayload, ctx: &mut Ctx) -> Result<Anlagearten, Error> {
        let mut arten = anlagearten(ctx).await?;
        let betrieb = decuma_buchhaltung::betrieb(ctx, None).await?;
        let heute = ctx.heute();
        if let Ok(plan) = journal::plan(ctx, betrieb, heute, false).await {
            for a in &mut arten {
                a.konto = plan.konto_der_regel(&a.konto).unwrap_or_else(|_| a.konto.clone());
                a.afa_konto = a
                    .afa_konto
                    .as_ref()
                    .map(|k| plan.konto_der_regel(k).unwrap_or_else(|_| k.clone()));
            }
        }
        Ok(Anlagearten { arten })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FertigstellenPayload {
    #[serde(rename = "asset_id", alias = "anlage_id")]
    pub anlage_id: Uuid,
    /// The day of completion or delivery (R 7.4 Abs. 1 EStR): the Abschreibung starts with it.
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    /// The kind it is completed into (abschluss anlagearten, written off linearly).
    #[serde(rename = "kind")]
    pub art: String,
    /// The useful life when it deviates from the proposal of the kind or none exists.
    #[serde(default)]
    #[serde(rename = "years")]
    pub jahre: Option<u32>,
    #[serde(default)]
    #[serde(rename = "origin")]
    pub herkunft: Option<Herkunft>,
    #[serde(default)]
    #[serde(rename = "rationale")]
    pub begruendung: Option<String>,
    /// Completed into a building (Bauten im Bau): what decides its rate (§ 7 Abs. 4 Satz 1 EStG);
    /// the day of completion is `datum`.
    #[serde(default)]
    pub gebaeude: Option<GebaeudeAngabe>,
    /// A building: how its first year is counted, volle_monate_mit_anschaffungsmonat (the
    /// person's answer to the proposal).
    #[serde(default)]
    pub erstes_jahr: Option<String>,
}

pub struct AnlageFertigstellen;

impl Command for AnlageFertigstellen {
    const NAME: &'static str = "asset.complete";
    const DESCRIPTION: &'static str = "Complete an Anlage im Bau or an Anzahlung: an Umbuchung of its cost to the Konto of its kind on the day of completion, from which the Abschreibung runs (a building at its rate of § 7 Abs. 4 EStG); the Anlagenspiegel shows it as Umbuchung.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = FertigstellenPayload;
    type Output = AnlageZeile;
    async fn handle(p: FertigstellenPayload, ctx: &mut Ctx) -> Result<AnlageZeile, Error> {
        let (a, _) = eine_anlage(ctx, p.anlage_id).await?;
        let arten = anlagearten(ctx).await?;
        let im_bau = a
            .art
            .as_deref()
            .and_then(|s| arten.iter().find(|x| x.schluessel == s))
            .is_some_and(|x| x.afa == "im_bau");
        if !im_bau || a.anlage.im_bau.is_some() || a.anlage.abgang.is_some() {
            return Err(err(
                Code::Conflict,
                "only an Anlage im Bau or an Anzahlung not completed yet is completed",
                "Fertigstellen lässt sich nur eine Anlage im Bau oder eine Anzahlung, die noch nicht fertiggestellt ist.",
            ));
        }
        if p.datum < a.anlage.lieferung {
            return Err(err(
                Code::Validation,
                "the completion lies before the first cost",
                "Die Fertigstellung liegt vor dem ersten Zugang.",
            ));
        }
        let ziel = arten
            .iter()
            .find(|x| x.schluessel == p.art && matches!(x.afa.as_str(), "linear" | "gebaeude"))
            .cloned()
            .ok_or_else(|| {
                let liste: Vec<&str> = arten
                    .iter()
                    .filter(|x| matches!(x.afa.as_str(), "linear" | "gebaeude"))
                    .map(|x| x.schluessel.as_str())
                    .collect();
                err(
                    Code::Validation,
                    format!("{} is no kind that is written off", p.art),
                    format!("{} ist keine Art, die abgeschrieben wird.", p.art),
                )
                .next(format!("Use one of: {}", liste.join(", ")))
                .next_de(format!("Nimm eine von: {}", liste.join(", ")))
            })?;
        let jahr = sperre::wj_jahr(p.datum, sperre::wj_monat(ctx, p.datum).await?);
        let j = jahr_laden(ctx, jahr, false).await?;
        // A building (kb anlagenverzeichnis-und-afa.md, "Anlagen im Bau"): its rate by the person's
        // answers with the day of completion, the first year as on acquisition; no useful life.
        let (jahre, herkunft, satz, erstes) = if ziel.afa == "gebaeude" {
            let roh = anlagearten_roh(ctx).await?;
            let (satz, erstes) = gebaeude_satz(
                &j,
                &roh,
                &ziel,
                p.gebaeude.as_ref(),
                Some(p.datum),
                p.datum,
                p.erstes_jahr.as_deref(),
                a.anlage.anschaffungskosten,
            )?;
            (None, None, Some(satz), erstes)
        } else {
            let vorschlag = ziel
                .jahre
                .zip(ziel.herkunft.clone())
                .map(|(jahre, herkunft)| afa::Vorschlag {
                    schluessel: ziel.schluessel.clone(),
                    bezeichnung: Some(ziel.bezeichnung.clone()),
                    jahre,
                    herkunft,
                    fundstelle: ziel.fundstelle.clone().unwrap_or_default(),
                    voll_im_ersten_jahr_zulaessig: ziel.voll_im_ersten_jahr_zulaessig,
                });
            let eingabe = p.jahre.map(|n| {
                (
                    n,
                    p.herkunft.unwrap_or(Herkunft::EigeneSchaetzung),
                    p.begruendung.as_deref().unwrap_or(""),
                )
            });
            let (jahre, herkunft, _) =
                verzeichnis::nutzungsdauer(vorschlag.as_ref(), eingabe).map_err(|f| frage_fehler(ctx, f, &j))?;
            (
                Some(jahre as i32),
                Some(
                    serde_json::to_value(herkunft)
                        .map_err(internal)?
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                ),
                None,
                None,
            )
        };
        let neu = j.k(&ziel.konto)?;
        let alt = a.anlage.konto.clone();
        let betrag = a.anlage.anschaffungskosten;
        let beleg = journal::eigenbeleg_anlegen(
            ctx,
            &EigenbelegEingabe {
                begruendung: tx(
                    ctx,
                    format!("Completion of {}", a.anlage.bezeichnung),
                    format!("Fertigstellung von {}", a.anlage.bezeichnung),
                ),
                empfaenger: "-".into(),
                zweck: tx(
                    ctx,
                    format!("Umbuchung from Konto {alt} to Konto {neu} (R 7.4 Abs. 1 EStR)"),
                    format!("Umbuchung von Konto {alt} auf Konto {neu} (R 7.4 Abs. 1 EStR)"),
                ),
            },
            p.datum,
            betrag,
            None,
        )
        .await?;
        let zeile = |konto: &str, seite| Zeile {
            konto: konto.into(),
            seite,
            betrag,
            steuerschluessel: None,
            steuerschluessel_ab: None,
            rolle: None,
            meldedatum: None,
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        };
        let (buchung, _) = journal::buchen(
            ctx,
            &j.plan,
            Neu {
                betrieb: j.betrieb,
                datum: p.datum,
                text: format!("Fertigstellung {}", a.anlage.bezeichnung),
                zeilen: vec![zeile(&neu, Seite::Soll), zeile(&alt, Seite::Haben)],
                belege: vec![beleg],
                vorgang: None,
                storno_von: None,
                korrektur_von: None,
                erfassung: Some(json!({ "fertigstellung": p.anlage_id })),
            },
        )
        .await?;
        sqlx::query(
            "insert into anlage_aenderung (mandant_id, id, anlage_id, art, jahre, herkunft, begruendung, fertig_am, konto, art_neu, buchung_id, erfasst_am, satz, erstes_jahr, nr)
             values ($1, $2, $3, 'fertigstellung', $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, (select coalesce(max(nr), 0) + 1 from anlage_aenderung where anlage_id = $3))",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(p.anlage_id)
        .bind(jahre)
        .bind(herkunft)
        .bind(p.begruendung.as_deref().map(str::trim))
        .bind(p.datum)
        .bind(&neu)
        .bind(&ziel.schluessel)
        .bind(buchung)
        .bind(ctx.now)
        .bind(satz)
        .bind(erstes)
        .execute(ctx.db())
        .await?;
        let (mut a, j) = eine_anlage(ctx, p.anlage_id).await?;
        a.plan = plan_von(&a.anlage, &j, &afa_gebucht(ctx, j.betrieb).await?);
        Ok(a)
    }
}

// ---------- the person's input and the loans ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AbschlussAngabePayload")]
#[serde(deny_unknown_fields)]
pub struct AngabePayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// hebesatz, verlustvortrag_koerperschaftsteuer and verlustvortrag_gewerbesteuer (`betrag`, the
    /// remaining amount of the last Feststellungsbescheid, 0 if none), arbeitnehmer, vorjahr, holding,
    /// rueckstellung_<art>,
    /// rechnungsabgrenzung_<n>, verzicht_<schluessel>, haftungsverhaeltnisse, vorschuesse_geschaeftsfuehrer,
    /// einzelwertberichtigung (`betrag`, and `posten_id` of the Forderung: its final loss in a later
    /// year takes the posted amount first, receivable.write_off).
    pub schluessel: String,
    pub wert: Value,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AbschlussErfasst")]
pub struct Erfasst {
    pub id: Uuid,
}

pub struct AbschlussAngabe;

impl Command for AbschlussAngabe {
    const NAME: &'static str = "closing.set_input";
    const DESCRIPTION: &'static str = "Record the person's answer to a question of the closing of a Wirtschaftsjahr (an amount, a period, a decision or a decline); an amount of judgement is accepted from a person or an API-Schlüssel of the Mandant, never from a Regel or the Agent.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AngabePayload;
    type Output = Erfasst;
    async fn handle(p: AngabePayload, ctx: &mut Ctx) -> Result<Erfasst, Error> {
        if matches!(ctx.actor, Actor::Regel { .. } | Actor::Agent { .. }) {
            return Err(err(
                Code::NeedsHuman,
                "an amount or decision of the closing comes from a person of the Mandant",
                "Ein Betrag oder eine Entscheidung des Abschlusses kommt von einem Menschen.",
            )
            .next(format!(
                "A person answers in the workbook: #/steuern/jahresabschluss/{}/buchungen",
                p.jahr
            ))
            .next_de(format!(
                "Ein Mensch antwortet in der Arbeitsmappe: #/steuern/jahresabschluss/{}/buchungen",
                p.jahr
            )));
        }
        let j = jahr_laden(ctx, p.jahr, false).await?;
        if sperre::lage(ctx, j.betrieb, j.jahr).await? == Lage::Gesperrt {
            return Err(sperre::gesperrt(j.jahr));
        }
        if p.schluessel
            .strip_prefix("verzicht_")
            .is_some_and(|s| buchungen::UG_OHNE_VERZICHT.contains(&s))
        {
            return Err(err(
                Code::Validation,
                "the statutory reserve of a UG is formed by law (§ 5a Abs. 3 GmbHG); it cannot be declined",
                "Die gesetzliche Rücklage der UG ist zu bilden (§ 5a Abs. 3 GmbHG); auf die Einstellung kann nicht verzichtet werden.",
            )
            .next("Post the closing entries of the reserve once the other closing entries are posted.")
            .next_de("Die Einstellung buchen, sobald die übrigen Abschlussbuchungen gebucht sind"));
        }
        if p.schluessel == "ug_verlustvortrag"
            && !matches!(p.wert["lesart"].as_str(), Some("stichtag" | "jahresbeginn"))
        {
            return Err(err(
                Code::Validation,
                "ug_verlustvortrag is the reading of the Verlustvortrag: lesart stichtag or jahresbeginn",
                "ug_verlustvortrag ist die Lesart des Verlustvortrags: lesart stichtag oder jahresbeginn.",
            ));
        }
        if p.schluessel == "hebesatz"
            && let Some(h) = p.wert["prozent"].as_str().and_then(|x| x.parse::<Betrag>().ok())
            && let Err(min) = steuern::hebesatz_pruefen(h, &j.r.saetze)
        {
            return Err(err(
                Code::Validation,
                format!(
                    "a Hebesatz below {min} percent does not exist for {}: check the value of the Gemeinde",
                    j.jahr
                ),
                format!(
                    "Einen Hebesatz unter {min} Prozent gibt es für {} nicht: Prüfe den Wert der Gemeinde.",
                    j.jahr
                ),
            )
            .next("Give the Hebesatz of the Gemeinde for the year.")
            .next_de("Hebesatz der Gemeinde für das Jahr angeben"));
        }
        if p.schluessel.starts_with("verlustvortrag_")
            && !p.wert["betrag"]
                .as_str()
                .and_then(|x| x.parse::<Betrag>().ok())
                .is_some_and(|b| b >= Betrag::ZERO)
        {
            return Err(err(
                Code::Validation,
                "a loss carried forward is an amount of zero or more (betrag)",
                "Ein Verlustvortrag ist ein Betrag von null oder mehr.",
            )
            .next("Give the remaining amount of the last Feststellungsbescheid, 0 if none was issued.")
            .next_de(
                "Verbleibenden Betrag laut letztem Feststellungsbescheid angeben, 0, wenn keiner festgestellt ist",
            ));
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into abschluss_angabe (mandant_id, id, betrieb_id, jahr, schluessel, wert, actor, erfasst_am, nr) values ($1, $2, $3, $4, $5, $6, $7, $8,
               (select coalesce(max(nr), 0) + 1 from abschluss_angabe where betrieb_id = $3 and jahr = $4 and schluessel = $5))",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(j.betrieb)
        .bind(p.jahr)
        .bind(&p.schluessel)
        .bind(&p.wert)
        .bind(actor(ctx))
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Erfasst { id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DarlehenNeu {
    pub konto: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    pub zins_prozent: Betrag,
    #[serde(rename = "start")]
    pub beginn: NaiveDate,
    #[serde(rename = "end")]
    pub ende: NaiveDate,
    /// The lender is a Gesellschafter (§ 42 Abs. 3 GmbHG).
    pub gesellschafter: bool,
}

pub struct DarlehenAnlegen;

impl Command for DarlehenAnlegen {
    const NAME: &'static str = "loan.create";
    const DESCRIPTION: &'static str = "Record a loan with amount, rate and term on its Konto; the interest of the year follows as an Abschlussbuchung, the remaining term feeds the Vermerke.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = DarlehenNeu;
    type Output = Erfasst;
    async fn handle(p: DarlehenNeu, ctx: &mut Ctx) -> Result<Erfasst, Error> {
        let b = decuma_buchhaltung::betrieb(ctx, None).await?;
        if p.betrag <= Betrag::ZERO || p.zins_prozent < Betrag::ZERO || p.ende < p.beginn {
            return Err(err(
                Code::Validation,
                "amount, rate or term are not valid",
                "Betrag, Zins oder Laufzeit sind nicht gültig.",
            ));
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into darlehen (mandant_id, id, betrieb_id, konto, bezeichnung, betrag, zins_prozent, beginn, ende, gesellschafter, angelegt_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(b)
        .bind(&p.konto)
        .bind(&p.bezeichnung)
        .bind(p.betrag)
        .bind(p.zins_prozent)
        .bind(p.beginn)
        .bind(p.ende)
        .bind(p.gesellschafter)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Erfasst { id })
    }
}

// ---------- checks, proposals and the workbook ----------

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "AbschlussPruefung")]
pub struct Pruefung {
    pub schluessel: String,
    /// geprueft, hinweis or offen.
    pub stand: String,
    pub text: String,
    #[serde(rename = "amount")]
    pub betrag: Option<Betrag>,
    /// Where it is fixed (a route of the app).
    #[serde(rename = "route")]
    pub ort: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "marker")]
    pub markierung: Option<Markierung>,
    /// The Steuerschlüssel a check is about (the Verprobung per key); the text names it in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steuerschluessel: Option<String>,
    /// The differing items, one sentence each (tolerance zero; a check never books).
    pub posten: Vec<String>,
    /// What the person does next; none when the check passes.
    #[serde(rename = "next_step")]
    pub naechster_schritt: Option<String>,
}

/// The check `leistungstage` (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Belege ohne
/// Buchung am Jahresende", Nummer 6; "Tag der Leistung, wenn der Beleg keinen nennt", Nummer 4,
/// Bilanzierung): the booked small-amount invoices and tickets of the year without a day of the
/// supply from which no Vorsteuer can arise, and the Belege booked while waiting for the corrected
/// invoice, each with its Belegdatum as the proposal. One answer
/// confirms the list: `closing.set_input` with schluessel `leistungstage` and wert `{ "confirmed":
/// true, "days": { "<Beleg number>": "YYYY-MM-DD" } }` (a day the person names instead of the
/// proposal). A day after the Stichtag moves the expense to the next year; Decuma books nothing.
async fn leistungstage(ctx: &mut Ctx, j: &Jahr) -> Result<Pruefung, Error> {
    use decuma_buchhaltung::eingang::{Belegart, Felder};
    // A Beleg booked while it waits for the corrected invoice (no day of the supply, no Vorsteuer)
    // is listed too (Nummer 6; re-lesen-001).
    let rows: Vec<(i64, Value, bool)> = sqlx::query_as(
        "select b.nummer, d.felder, exists(select 1 from berichtigung_erwartet e where e.beleg_id = b.id and e.zugang is null)
           from beleg b left join vorgang v on v.id = b.vorgang_id
           join lateral (select felder from belegdaten x where x.beleg_id = b.id order by x.erfasst_am desc, x.nr desc limit 1) d on true
         where (v.id is null or v.betrieb_id = $1) and exists (select 1 from buchung_beleg x where x.beleg_id = b.id)
         order by b.nummer",
    )
    .bind(j.betrieb)
    .fetch_all(ctx.db())
    .await?;
    let ku = decuma_buchhaltung::regeln::status(ctx, j.stichtag)
        .await
        .is_ok_and(|s| s.kleinunternehmer);
    let belege: Vec<(i64, NaiveDate, Option<NaiveDate>, bool)> = rows
        .into_iter()
        .filter_map(|(nr, f, wartet)| {
            let f: Felder = serde_json::from_value(f).ok()?;
            let art = f.belegart.as_ref().map(|b| b.wert);
            if !wartet && !matches!(art, Some(Belegart::Kleinbetragsrechnung | Belegart::Fahrausweis)) {
                return None;
            }
            Some((
                nr,
                f.belegdatum.as_ref()?.wert,
                f.leistungsdatum.as_ref().map(|x| x.wert),
                !wartet && decuma_buchhaltung::supply_date::vorsteuer_possible(&f, ku),
            ))
        })
        .collect();
    let liste = decuma_buchhaltung::supply_date::year_end_list(&belege, j.beginn, j.stichtag, true);
    let antwort = angabe(ctx, j, "leistungstage").await?;
    let bestaetigt = antwort.as_ref().is_some_and(|a| a["confirmed"] == true);
    let jahr = j.jahr;
    let mut posten = vec![];
    for (nr, vorschlag) in &liste {
        let tag = antwort
            .as_ref()
            .and_then(|a| a["days"][nr.to_string()].as_str())
            .and_then(|d| d.parse::<NaiveDate>().ok())
            .unwrap_or(*vorschlag);
        let t = ctx.sprache.tag(tag);
        posten.push(match (bestaetigt, tag > j.stichtag) {
            (true, true) => tx(
                ctx,
                format!("Beleg {nr}: day of the supply {t}, after the Stichtag: the expense belongs to the next year. How it stands at the Stichtag is your decision; Decuma books nothing by itself."),
                format!("Beleg {nr}: Tag der Leistung {t}, nach dem Stichtag: Der Aufwand gehört in das folgende Geschäftsjahr. Wie er am Stichtag ausgewiesen wird, entscheidest du; Decuma bucht dafür nichts von sich aus."),
            ),
            (true, false) => continue,
            (false, _) => tx(
                ctx,
                format!("Beleg {nr}: proposal for the day of the supply {t} (the Belegdatum)."),
                format!("Beleg {nr}: Vorschlag für den Tag der Leistung {t} (das Belegdatum)."),
            ),
        });
    }
    let offen = !liste.is_empty() && !bestaetigt;
    Ok(Pruefung {
        schluessel: "leistungstage".into(),
        stand: if offen {
            "offen"
        } else if !posten.is_empty() {
            "hinweis"
        } else {
            "geprueft"
        }
        .into(),
        text: tx(
            ctx,
            format!("{} Belege of {jahr} without a day of the supply and without Vorsteuer.", liste.len()),
            format!("{} Belege aus {jahr} ohne Tag der Leistung und ohne Vorsteuer.", liste.len()),
        ),
        betrag: None,
        ort: format!("#/steuern/jahresabschluss/{jahr}/buchungen"),
        markierung: None,
        steuerschluessel: None,
        posten,
        naechster_schritt: offen.then(|| {
            tx(
                ctx,
                "Confirm the days of the list in one answer, or give another day where a Beleg differs (closing.set_input, leistungstage).",
                "Bestätige die Tage der Liste mit einer Antwort, oder gib einen anderen Tag an, wo ein Beleg abweicht.",
            )
        }),
    })
}

/// The check `gutschrift_rest` (kb buchfuehrung/skonto-anzahlung-forderungsausfall.md, "Erhaltene
/// Gutschrift", Nummer 3; catalog ja-abschluss-052): a supplier's correction of the year whose part
/// on consideration already paid is not booked yet (it counts only when the money comes back or is
/// offset, Abschnitt 17.1 Abs. 2 Satz 3 UStAE): listed with the open part; Decuma books nothing.
async fn gutschrift_rest(ctx: &mut Ctx, j: &Jahr) -> Result<Pruefung, Error> {
    let rows: Vec<(i64, Betrag, Betrag)> = sqlx::query_as(
        "select b.nummer, (d.felder->'brutto'->>'wert')::numeric,
                coalesce((select sum(l.betrag) from buchung_beleg bb join buchung x on x.id = bb.buchung_id join buchungszeile l on l.buchung_id = x.id
                   where bb.beleg_id = b.id and l.seite = 'soll' and x.storno_von is null and not exists (select 1 from buchung s where s.storno_von = x.id)), 0)
           from beleg b left join vorgang v on v.id = b.vorgang_id
           join lateral (select felder from belegdaten x where x.beleg_id = b.id order by x.erfasst_am desc, x.nr desc limit 1) d on true
          where (v.id is null or v.betrieb_id = $1) and d.felder->'belegart'->>'wert' = 'credit_note'
            and d.felder->'corrects_invoice_number' is not null
            and (d.felder->'belegdatum'->>'wert')::date between $2 and $3
            and exists (select 1 from buchung_beleg bb where bb.beleg_id = b.id)
          order by b.nummer",
    )
    .bind(j.betrieb)
    .bind(j.beginn)
    .bind(j.stichtag)
    .fetch_all(ctx.db())
    .await?;
    let posten: Vec<String> = rows
        .iter()
        .filter(|(_, brutto, gebucht)| brutto > gebucht)
        .map(|(nr, brutto, gebucht)| {
            let rest = *brutto - *gebucht;
            tx(
                ctx,
                format!("Beleg {nr}: {} of the correction concern consideration already paid and are not booked: record the repayment or the offset; until then no correction of the Vorsteuer.", eur_en(rest)),
                format!("Beleg {nr}: {} Euro der Korrektur betreffen schon gezahltes Entgelt und sind nicht gebucht: Erfasse die Rückzahlung oder Verrechnung; bis dahin keine Berichtigung der Vorsteuer.", euro(rest)),
            )
        })
        .collect();
    let jahr = j.jahr;
    Ok(Pruefung {
        schluessel: "gutschrift_rest".into(),
        stand: if posten.is_empty() { "geprueft" } else { "hinweis" }.into(),
        text: tx(
            ctx,
            format!(
                "{} corrections of suppliers of {jahr} with a part on consideration already paid that is not booked.",
                posten.len()
            ),
            format!(
                "{} Korrekturen von Lieferanten aus {jahr} mit einem nicht gebuchten Teil auf schon gezahltes Entgelt.",
                posten.len()
            ),
        ),
        betrag: None,
        ort: format!("#/steuern/jahresabschluss/{jahr}/buchungen"),
        markierung: None,
        steuerschluessel: None,
        naechster_schritt: (!posten.is_empty()).then(|| {
            tx(
                ctx,
                "Record the repayment or the offset when it happens (bank_transaction.assign or payment.record).",
                "Erfasse die Rückzahlung oder Verrechnung, wenn sie geschieht.",
            )
        }),
        posten,
    })
}

/// The Basis of the Wirtschaftsjahr (comparison: the previous Stichtag).
async fn basis(ctx: &mut Ctx, j: &Jahr) -> Result<Basis, Error> {
    decuma_auswertung::basis(
        ctx,
        &Berichtsabfrage {
            von: Some(j.beginn),
            bis: Some(j.stichtag),
            ..Default::default()
        },
        true,
    )
    .await
}

/// The checks before the close (kb jahresabschluss/abschlussbuchungen.md, Abschnitt 1 and 8):
/// tolerance zero, each lists its differing items with the next step and blocks nothing by itself;
/// only `year.festschreiben` asks for a confirmation with a reason while one is open.
async fn pruefungen(ctx: &mut Ctx, j: &Jahr, b: &Basis) -> Result<Vec<Pruefung>, Error> {
    let mut out = vec![];
    let neu = |ctx: &Ctx,
               schluessel: &str,
               offen: bool,
               hinweis: bool,
               en: String,
               de: String,
               betrag: Option<Betrag>,
               ort: &str| Pruefung {
        schluessel: schluessel.into(),
        stand: if offen {
            "offen"
        } else if hinweis {
            "hinweis"
        } else {
            "geprueft"
        }
        .into(),
        text: tx(ctx, en, de),
        betrag: betrag.map(crate::zwei),
        ort: ort.into(),
        markierung: None,
        steuerschluessel: None,
        posten: vec![],
        naechster_schritt: None,
    };
    let jahr = j.jahr;
    // Belege without a Buchung (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Belege ohne
    // Buchung am Jahresende"); a Beleg closed without a Buchung carries its reason.
    #[allow(clippy::type_complexity)]
    let belege: Vec<(i64, chrono::DateTime<chrono::Utc>, Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "select b.nummer, b.eingang_am, d.felder->'belegdatum'->>'wert', d.felder->'leistungsdatum'->>'wert', d.felder->'netto'->>'wert'
         from beleg b left join vorgang v on v.id = b.vorgang_id
           left join lateral (select felder from belegdaten x where x.beleg_id = b.id order by x.erfasst_am desc, x.nr desc limit 1) d on true
         where b.eigenbeleg is null and b.dublette_von is null and (v.id is null or v.betrieb_id = $1)
           and coalesce(v.zustand, '') not in ('gebucht', 'erledigt_ohne_buchung')
           and not exists (select 1 from buchung_beleg x where x.beleg_id = b.id)
           and not exists (select 1 from beleg n where b.id = any(n.ersetzt))
         order by b.nummer",
    )
    .bind(j.betrieb)
    .fetch_all(ctx.db())
    .await?;
    let mut p = neu(
        ctx,
        "belege",
        false,
        false,
        String::new(),
        String::new(),
        None,
        "#/eingang",
    );
    for (nr, eingang, datum, leistung, netto) in belege {
        let eingang = ctx.zeitzone().tag(eingang);
        let datum: Option<NaiveDate> = datum.and_then(|d| d.parse().ok());
        let leistung: Option<NaiveDate> = leistung.and_then(|d| d.parse().ok());
        let tag = ctx.sprache.tag(datum.unwrap_or(eingang));
        let posten = match pruefen::beleg(j.beginn, j.stichtag, datum, eingang, leistung.map(|l| (l, l))) {
            None => continue,
            Some(OffenerBeleg::ImJahr) => tx(
                ctx,
                format!("Beleg {nr} of {tag} has no Buchung: book it, or close it without a Buchung with its reason."),
                format!(
                    "Beleg {nr} vom {tag} hat keine Buchung: Buche ihn oder schließe ihn mit Grund ohne Buchung ab."
                ),
            ),
            Some(OffenerBeleg::NachStichtag { vorsteuer: (y, m) }) => {
                let vorschlag = netto
                    .and_then(|n| n.parse::<Betrag>().ok())
                    .map(|n| {
                        (
                            format!(" Proposed expense of {jahr}: {} net.", eur_en(n)),
                            format!(" Vorschlag: Aufwand {jahr} von {} Euro netto.", euro(n)),
                        )
                    })
                    .unwrap_or_default();
                tx(
                    ctx,
                    format!(
                        "Beleg {nr} of {tag} is for a Leistung of {jahr}: the expense belongs to {jahr}.{} Whether as a Verbindlichkeit or as a Rückstellung depends on your case; Decuma does not decide it. Book it in {jahr} as you decide; the Vorsteuer belongs to {y}-{m:02}.",
                        vorschlag.0
                    ),
                    format!(
                        "Beleg {nr} vom {tag} gehört zu einer Leistung aus {jahr}: Der Aufwand gehört in das Jahr {jahr}.{} Ob als Verbindlichkeit oder als Rückstellung, hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche ihn so in {jahr}; die Vorsteuer gehört in den {}.",
                        vorschlag.1,
                        crate::monat(y, m)
                    ),
                )
            }
            Some(OffenerBeleg::OhneLeistung) => tx(
                ctx,
                format!("Beleg {nr} of {tag} has no date of the Leistung: give it, then it is assigned to its year."),
                format!(
                    "Beleg {nr} vom {tag} hat kein Leistungsdatum: Trage es ein, dann ordnet Decuma den Beleg seinem Jahr zu."
                ),
            ),
        };
        p.posten.push(posten);
    }
    let n = p.posten.len();
    p.stand = if n > 0 { "offen" } else { "geprueft" }.into();
    p.text = tx(
        ctx,
        format!("{n} Belege of the year have no Buchung."),
        format!("{n} Belege des Jahres haben keine Buchung."),
    );
    if n > 0 {
        p.naechster_schritt = Some(tx(
            ctx,
            "Book each one or close it without a Buchung with its reason.",
            "Buche jeden oder schließe ihn mit Grund ohne Buchung ab.",
        ));
    }
    out.push(p);
    // Expenses whose invoice is still to come (kb, "Ausgabe bezahlt, Rechnung folgt", 1).
    let follows = decuma_buchhaltung::anzahlung::follows_open(ctx, j.stichtag).await?;
    if !follows.is_empty() {
        let n = follows.len();
        let mut p = neu(
            ctx,
            "invoices_to_follow",
            false,
            true,
            format!("{n} expenses are booked gross while their invoice follows."),
            format!("{n} Ausgaben sind brutto gebucht, ihre Rechnung folgt."),
            Some(follows.iter().map(|f| f.betrag).sum()),
            "#/eingang",
        );
        p.posten = follows
            .iter()
            .map(|f| {
                format!(
                    "{} {} {}",
                    ctx.sprache.tag(f.datum),
                    f.payee.as_deref().unwrap_or_default(),
                    ctx.sprache.eur(f.betrag)
                )
            })
            .collect();
        out.push(p);
    }
    out.push(leistungstage(ctx, j).await?);
    out.push(gutschrift_rest(ctx, j).await?);
    let ohne: i64 = sqlx::query_scalar(
        "select count(*) from bankumsatz u join bankkonto k on k.id = u.bankkonto_id where k.betrieb_id = $1 and u.buchungstag between $2 and $3
           and not exists (select 1 from zuordnung z where z.umsatz_id = u.id)
           and not exists (select 1 from bankumsatz_vorgang x where x.umsatz_id = u.id)",
    )
    .bind(j.betrieb)
    .bind(j.beginn)
    .bind(j.stichtag)
    .fetch_one(ctx.db())
    .await?;
    out.push(neu(
        ctx,
        "bankumsaetze",
        ohne > 0,
        false,
        format!("{ohne} Bankumsätze of the year have no Abgleich."),
        format!("{ohne} Bankumsätze des Jahres sind nicht abgeglichen."),
        None,
        "#/bank",
    ));
    let salden = b.salden_bis(j.stichtag);
    // In euro: an account in another currency with the euro amounts of its lines and its
    // conversions at a Stichtag.
    let bank: Vec<(Uuid, String, String, Betrag, Betrag)> = sqlx::query_as(
        "select k.id, k.name, k.konto, coalesce(k.anfangssaldo_eur, k.anfangssaldo), coalesce((select sum(u.betrag) from bankumsatz u where u.bankkonto_id = k.id and u.buchungstag <= $2), 0)
         from bankkonto k where k.betrieb_id = $1",
    )
    .bind(j.betrieb)
    .bind(j.stichtag)
    .fetch_all(ctx.db())
    .await?;
    for (id, name, konto, anfang, summe) in bank {
        let summe = summe + umrechnungen(ctx, j.betrieb, id, &konto, j.stichtag).await?;
        let buch = salden.get(&konto).copied().unwrap_or_default();
        let d = buch - (anfang + summe);
        let mut p = neu(
            ctx,
            "bank",
            !d.is_zero(),
            false,
            format!(
                "Bankkonto {name}: book balance {}, statements {}; difference {}. A difference is clarified, never booked away.",
                eur_en(buch),
                eur_en(anfang + summe),
                eur_en(d)
            ),
            format!(
                "Bankkonto {name}: Buchsaldo {} Euro, Auszüge {} Euro, Differenz {} Euro. Eine Differenz wird geklärt, nie ausgebucht.",
                euro(buch),
                euro(anfang + summe),
                euro(d)
            ),
            Some(d),
            "#/bank",
        );
        if !d.is_zero() {
            p.naechster_schritt = Some(tx(
                ctx,
                "Compare the Buchungen of the Konto with the statements and book what is missing.",
                "Vergleiche die Buchungen des Kontos mit den Auszügen und buche, was fehlt.",
            ));
        }
        out.push(p);
    }
    {
        let op = decuma_auswertung::forderungen(ctx, j.stichtag).await?;
        for (rolle, summe, en, de) in [
            ("forderungen", op.summe_forderungen, "Forderungen", "Forderungen"),
            (
                "verbindlichkeiten",
                -op.summe_verbindlichkeiten.abs(),
                "Verbindlichkeiten",
                "Verbindlichkeiten",
            ),
        ] {
            if let Ok(k) = j.plan.konto_der_rolle(rolle) {
                let s = salden.get(&k).copied().unwrap_or_default();
                let d = s - summe;
                let mut p = neu(
                    ctx,
                    &format!("offene_posten_{rolle}"),
                    !d.is_zero(),
                    false,
                    format!("Offene Posten of the {en} against Konto {k}: difference {}.", eur_en(d)),
                    format!("Offene Posten der {de} gegen Konto {k}: Differenz {} Euro.", euro(d)),
                    Some(d),
                    "#/offene-posten",
                );
                if !d.is_zero() {
                    p.naechster_schritt = Some(tx(
                        ctx,
                        format!("Find the Buchung on Konto {k} without its Offener Posten."),
                        format!("Suche die Buchung auf Konto {k} ohne ihren Offenen Posten."),
                    ));
                }
                out.push(p);
            }
        }
    }
    // Clearing Konten at zero. The withheld Kapitalertragsteuer (SKR04 3760, SKR03 1746) keeps
    // the rest of the rounding to full euro (§ 44 Abs. 1 Satz 6 EStG) on its line; it is never
    // booked away, the person decides its booking.
    let kapest = if j.plan.version.kennung == "skr03" {
        "1746"
    } else {
        "3760"
    };
    let mut klaerung: Vec<(String, bool)> = ["1460", "3790"]
        .into_iter()
        .filter_map(|x| j.k(x).ok())
        .map(|k| (k, false))
        .collect();
    klaerung.push((kapest.to_string(), true));
    // A customer's payment at a payment provider whose payout comes after the Stichtag is no open
    // difference of the Geldtransit Konto.
    let at_provider: Betrag = sqlx::query_scalar(
        "select coalesce(sum(z.betrag), 0) from zahlung z join buchung b on b.id = z.buchung_id
         where z.weg = 'payment_provider' and b.betrieb_id = $1 and z.datum <= $2
           and not exists (select 1 from buchung s where s.storno_von = b.id and s.datum <= $2)
           and not exists (select 1 from zuordnung o join bankumsatz u on u.id = o.umsatz_id
             where o.buchung_id = b.id and u.buchungstag <= $2
               and not exists (select 1 from zuordnung_loesung x where x.zuordnung_id = o.id))",
    )
    .bind(j.betrieb)
    .bind(j.stichtag)
    .fetch_one(ctx.db())
    .await?;
    let transit = j.k("1460").ok();
    for (k, rest) in klaerung {
        let open = if transit.as_ref() == Some(&k) {
            at_provider
        } else {
            Betrag::ZERO
        };
        let Some(s) = salden.get(&k).map(|s| *s - open).filter(|s| !s.is_zero()) else {
            continue;
        };
        let mut p = neu(
            ctx,
            "verrechnungskonten",
            true,
            false,
            format!("The clearing Konto {k} has a balance of {}.", eur_en(s)),
            format!("Das Verrechnungskonto {k} hat einen Saldo von {} Euro.", euro(s)),
            Some(s),
            "#/buchungen",
        );
        if rest && s.abs() < Betrag::ONE {
            p.text = tx(
                ctx,
                format!(
                    "Konto {k} keeps {} of withheld Kapitalertragsteuer. It comes from the rounding the law prescribes.",
                    eur_en(s.abs())
                ),
                format!(
                    "Auf Konto {k} stehen {} Euro einbehaltene Kapitalertragsteuer. Der Betrag stammt aus der gesetzlichen Rundung.",
                    euro(s.abs())
                ),
            );
            p.naechster_schritt = Some(tx(
                ctx,
                "How it is booked depends on your case; Decuma does not decide it. Book it as you decide and give the reason in the text of the Buchung.",
                "Wie der Betrag gebucht wird, hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche ihn so, wie du entscheidest, und nenne den Grund im Buchungstext.",
            ));
        } else {
            p.naechster_schritt = Some(tx(
                ctx,
                format!(
                    "Find the Buchungen on Konto {k} whose counterpart is missing; a difference is clarified, never booked away."
                ),
                format!(
                    "Suche die Buchungen auf Konto {k}, deren Gegenbuchung fehlt; eine Differenz wird geklärt, nie ausgebucht."
                ),
            ));
        }
        out.push(p);
    }
    // Tax provisions with a final payment in the year whose balance is not zero: the rest is
    // neither paid nor released.
    // The final payment is the Buchung of a recorded steuerzahlung of art bescheid and this
    // Steuerart (tax_payment.record).
    // ponytail: a debit on the provision Konto against a Bankkonto without any steuerzahlung record
    // (booked by hand or in the Abgleich) counts as a final payment too; a recorded payment of
    // another art never does.
    for (skr04, steuerart, en, de) in [
        (
            &j.r.konten.koerperschaftsteuer_rueckstellung,
            "koerperschaftsteuer",
            "Körperschaftsteuer",
            "Körperschaftsteuer",
        ),
        (
            &j.r.konten.solidaritaetszuschlag_rueckstellung,
            "solidaritaetszuschlag",
            "Solidaritätszuschlag",
            "Solidaritätszuschlag",
        ),
        (
            &j.r.konten.gewerbesteuer_rueckstellung,
            "gewerbesteuer",
            "Gewerbesteuer",
            "Gewerbesteuer",
        ),
    ] {
        let Ok(k) = j.k(skr04) else { continue };
        let bank: Vec<String> = j.plan.konto_der_rolle("bank").into_iter().collect();
        let gezahlt: Betrag = sqlx::query_scalar(
            "select coalesce(sum(l.betrag), 0) from buchungszeile l join buchung b on b.id = l.buchung_id
             where b.betrieb_id = $1 and l.konto = $2 and l.seite = 'soll' and b.datum between $3 and $4
               and b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id)
               and (exists (select 1 from steuerzahlung z where z.buchung_id = b.id and z.art = 'bescheid' and z.steuerart = $5)
                    or (not exists (select 1 from steuerzahlung z where z.buchung_id = b.id)
                        and exists (select 1 from buchungszeile g where g.buchung_id = b.id and g.seite = 'haben'
                                    and (g.konto = any($6) or exists (select 1 from bankkonto k
                                         where k.konto = g.konto and k.betrieb_id = b.betrieb_id)))))",
        )
        .bind(j.betrieb)
        .bind(&k)
        .bind(j.beginn)
        .bind(j.stichtag)
        .bind(steuerart)
        .bind(&bank)
        .fetch_one(ctx.db())
        .await?;
        let s = salden.get(&k).copied().unwrap_or_default();
        if gezahlt.is_zero() || s.is_zero() {
            continue;
        }
        let mut p = neu(
            ctx,
            "rueckstellungen",
            true,
            false,
            format!(
                "Provision for {en} (Konto {k}): final payment {} booked, balance still {}.",
                eur_en(gezahlt),
                eur_en(-s)
            ),
            format!(
                "Rückstellung für {de} (Konto {k}): Abschlusszahlung {} Euro gebucht, Saldo noch {} Euro.",
                euro(gezahlt),
                euro(-s)
            ),
            Some(-s),
            "#/buchungen",
        );
        p.naechster_schritt = Some(tx(
            ctx,
            "Book the rest: a provision not used is released, a payment above it is tax for an earlier year. Decuma books nothing by itself.",
            "Buche den Rest: Was von der Rückstellung nicht gebraucht wurde, wird aufgelöst; was die Zahlung darüber hinaus kostet, ist Steuer für ein Vorjahr. Decuma bucht nichts von sich aus.",
        ));
        out.push(p);
    }
    if let Ok(k) = j.plan.konto_der_rolle("gesellschafter")
        && let Some(s) = salden.get(&k).filter(|s| **s > Betrag::ZERO)
    {
        let mut p = neu(
            ctx,
            "soll_saldo_gesellschafter",
            false,
            true,
            format!(
                "Konto {k} of the Gesellschafter has a debit balance of {}. Whether this is a loan or a hidden distribution depends on your case; Decuma does not decide it and books nothing.",
                eur_en(*s)
            ),
            format!(
                "Das Konto {k} des Gesellschafters hat einen Soll-Saldo von {} Euro. Ob das ein Darlehen oder eine verdeckte Gewinnausschüttung ist, hängt von deinem Fall ab. Decuma entscheidet das nicht und bucht nichts.",
                euro(*s)
            ),
            Some(*s),
            "#/buchungen",
        );
        p.markierung = Some(Markierung::SollSaldoGesellschafter);
        p.naechster_schritt = Some(tx(
            ctx,
            "Record a loan with its terms (loan.create), or leave the balance as it is.",
            "Erfasse ein Darlehen mit seinen Bedingungen oder lass den Saldo, wie er ist.",
        ));
        out.push(p);
    }
    // Anlagenverzeichnis equals Journal (kb jahresabschluss/anlagenverzeichnis-und-afa.md, "Folgen
    // für die Software"): an Abschreibung of the year not posted yet counts as proposed.
    {
        let gebucht = gebuchte(ctx, j).await?;
        let alle = anlagen(ctx, j.betrieb).await?;
        let afa_konto = j.k(&j.r.konten.abschreibung_sachanlagen)?;
        let mut sa = salden.clone();
        let mut eintraege = vec![];
        let mut vorgeschlagen = false;
        for a in &alle {
            let (aufwand, schluessel) = match a.anlage.behandlung() {
                Behandlung::Gwg => (j.k("6260")?, "gwg"),
                Behandlung::Sammelposten => (j.k("6264")?, "sammelposten"),
                _ => (afa_konto.clone(), "abschreibung"),
            };
            let e = pruefen::Eintrag::von(
                &a.anlage,
                jahr,
                j.stichtag,
                &j.r,
                j.wj_monat,
                j.grenzen.rundung,
                &aufwand,
            );
            if !gebucht.contains_key(schluessel) {
                vorgeschlagen |= !e.afa.is_zero();
                *sa.entry(e.konto.clone()).or_default() -= e.afa;
                *sa.entry(e.aufwand.clone()).or_default() += e.afa;
            }
            eintraege.push(e);
        }
        let v = verzeichnis_lesen(ctx, j).await?;
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        for k in &v.offene_kaeufe {
            eintraege.push(pruefen::Eintrag {
                konto: k.konto.clone(),
                aufwand: afa_konto.clone(),
                buchwert: Betrag::ZERO,
                afa: Betrag::ZERO,
            });
        }
        let ab = pruefen::anlagen(&eintraege, &sa);
        let mut p = neu(
            ctx,
            "anlagen",
            false,
            false,
            String::new(),
            String::new(),
            None,
            &format!("#/steuern/jahresabschluss/{jahr}/anlagen"),
        );
        for x in ab.iter().filter(|x| !x.differenz.is_zero()) {
            p.posten.push(tx(
                ctx,
                format!(
                    "Konto {}: Journal{} {}, Anlagenverzeichnis {}, difference {}.",
                    x.konto,
                    if vorgeschlagen {
                        " with the proposed Abschreibung of the year"
                    } else {
                        ""
                    },
                    eur_en(x.journal),
                    eur_en(x.verzeichnis),
                    eur_en(x.differenz)
                ),
                format!(
                    "Konto {}: Journal{} {} Euro, Anlagenverzeichnis {} Euro, Differenz {} Euro.",
                    x.konto,
                    if vorgeschlagen {
                        " mit der vorgeschlagenen Abschreibung des Jahres"
                    } else {
                        ""
                    },
                    euro(x.journal),
                    euro(x.verzeichnis),
                    euro(x.differenz)
                ),
            ));
            // The check counts every purchase; a payroll Buchung is named only with "Sieht Lohn".
            for k in v
                .offene_kaeufe
                .iter()
                .filter(|k| k.konto == x.konto && !verborgen.contains_key(&k.buchung_id))
            {
                p.posten.push(tx(
                    ctx,
                    format!("Buchung {} of {} ({}), {}, has no entry in the Anlagenverzeichnis: create the Anlage from it, or rebook it if it is no Anlage.", k.nummer, k.datum, k.text, eur_en(k.betrag)),
                    format!("Buchung {} vom {} ({}) über {} Euro hat keinen Eintrag im Anlagenverzeichnis: Lege das Anlagegut dazu an oder buche sie um, wenn kein Anlagegut vorliegt.", k.nummer, ctx.sprache.tag(k.datum), k.text, euro(k.betrag)),
                ));
            }
            for a in alle.iter().filter(|a| {
                a.anlage.konto == x.konto && a.anlage.abgang.is_some_and(|t| t >= j.beginn && t <= j.stichtag)
            }) {
                let t = a.anlage.abgang.unwrap_or(j.stichtag);
                p.posten.push(tx(
                    ctx,
                    format!(
                        "{}: Abgang of {t} in the Anlagenverzeichnis; book the Abgang if it is not booked.",
                        a.anlage.bezeichnung
                    ),
                    format!(
                        "{}: Abgang am {} im Anlagenverzeichnis; buche den Abgang, wenn er nicht gebucht ist.",
                        a.anlage.bezeichnung,
                        ctx.sprache.tag(t)
                    ),
                ));
            }
        }
        let offen = ab.iter().any(|x| !x.differenz.is_zero());
        p.stand = if offen { "offen" } else { "geprueft" }.into();
        p.text = tx(
            ctx,
            if offen {
                "The Anlagenverzeichnis differs from the Journal."
            } else {
                "The Anlagenverzeichnis equals the Journal."
            },
            if offen {
                "Das Anlagenverzeichnis weicht vom Journal ab."
            } else {
                "Das Anlagenverzeichnis stimmt mit dem Journal überein."
            },
        );
        if offen {
            p.naechster_schritt = Some(tx(
                ctx,
                "Clarify each listed item; Decuma books no balancing entry.",
                "Kläre jeden genannten Posten; Decuma bucht keinen Ausgleich.",
            ));
        }
        out.push(p);
    }
    // Umsatzsteuer including the Vorauszahlungen (kb jahresabschluss/abschlussbuchungen.md,
    // Abschnitt 8): on the balances before the closing entry of the Umsatzsteuer.
    {
        let mut sa = salden.clone();
        if let Some(g) = gebuchte(ctx, j).await?.get("umsatzsteuer") {
            anwenden(&mut sa, &g.zeilen, -Betrag::ONE);
        }
        let ziel = j.k(&j.r.konten.umsatzsteuer_jahr)?;
        let va = j.k("3820").ok();
        let svz = j.k("3830").ok();
        let steuerkonten: Betrag = j
            .plan
            .konten
            .values()
            .filter(|k| k.art == "steuer" && k.seitenwechsel.as_deref() == Some("saldiert_finanzamt"))
            .filter(|k| k.nummer != ziel && Some(&k.nummer) != va.as_ref() && Some(&k.nummer) != svz.as_ref())
            .filter_map(|k| sa.get(&k.nummer))
            .sum();
        let s = |k: &Option<String>| k.as_ref().and_then(|k| sa.get(k)).copied().unwrap_or_default();
        let ms = decuma_meldung::befehle::im_jahr(ctx, j.beginn, j.stichtag).await?;
        let svz_betrag: Option<Betrag> = sqlx::query_scalar(
            "select betrag from sondervorauszahlung where jahr = $1 order by erfasst_am desc limit 1",
        )
        .bind(j.stichtag.year())
        .fetch_optional(ctx.db())
        .await?;
        // The payments tax_payment.record linked to their Voranmeldung, on the Vorauszahlungen
        // by the Stichtag.
        let erfasst: Vec<(String, Betrag)> = sqlx::query_as(
            "select z.schluessel, sum(l.betrag) from steuerzahlung z join buchung b on b.id = z.buchung_id
               join buchungszeile l on l.buchung_id = b.id and l.konto = $2 and l.seite = 'soll'
             where z.art = 'meldung' and b.betrieb_id = $1 and b.datum between $3 and $4
               and b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id)
             group by 1",
        )
        .bind(j.betrieb)
        .bind(&va)
        .bind(j.beginn)
        .bind(j.stichtag)
        .fetch_all(ctx.db())
        .await?;
        let meldungen: Vec<pruefen::Voranmeldung> = ms
            .iter()
            .map(|m| pruefen::Voranmeldung {
                meldung: m.bezeichnung.clone(),
                kz83: m.uebermittelt.unwrap_or(m.heute),
                kz83_heute: m.heute,
                faellig: m.faellig,
                uebermittelt: m.uebermittelt.is_some(),
                gezahlt: erfasst.iter().find(|x| x.0 == m.meldung).map(|x| x.1),
            })
            .collect();
        if !(ms.is_empty() && steuerkonten.is_zero() && s(&va).is_zero()) {
            let u = pruefen::umsatzsteuer(
                j.stichtag,
                ctx.heute(),
                steuerkonten,
                s(&va),
                s(&svz),
                &meldungen,
                svz_betrag,
            );
            let mut p = neu(
                ctx,
                "umsatzsteuer",
                !u.stimmt,
                false,
                format!(
                    "Umsatzsteuer of the year: Konten {}, Voranmeldungen and Sondervorauszahlung {}, difference {}; debt by the books {}, not yet due at the Stichtag {}.",
                    eur_en(u.saldo_steuerkonten),
                    eur_en(u.vorauszahlungssoll),
                    eur_en(u.differenz_angemeldet),
                    eur_en(u.schuld_laut_buechern),
                    eur_en(u.am_stichtag_noch_nicht_faellig)
                ),
                format!(
                    "Umsatzsteuer des Jahres: Konten {} Euro, Voranmeldungen und Sondervorauszahlung {} Euro, Differenz {} Euro; Schuld laut Büchern {} Euro, am Stichtag noch nicht fällig {} Euro.",
                    euro(u.saldo_steuerkonten),
                    euro(u.vorauszahlungssoll),
                    euro(u.differenz_angemeldet),
                    euro(u.schuld_laut_buechern),
                    euro(u.am_stichtag_noch_nicht_faellig)
                ),
                Some(u.differenz_angemeldet),
                "#/steuern",
            );
            let faellig = |b: &str| {
                ms.iter()
                    .find(|m| m.bezeichnung == b)
                    .and_then(|m| m.faellig)
                    .map(|f| (f.to_string(), ctx.sprache.tag(f)))
                    .unwrap_or_default()
            };
            for (m, x) in &u.noch_nicht_abgegeben {
                let (en, de) = faellig(m);
                p.posten.push(tx(
                    ctx,
                    format!("{m}: not transmitted yet, due on {en}; Kennzahl 83 by the books {} is part of the debt not yet due.", eur_en(*x)),
                    format!("{m}: noch nicht abgegeben, fällig am {de}; Kennzahl 83 nach den Büchern {} Euro gehört zur noch nicht fälligen Schuld.", euro(*x)),
                ));
            }
            for (m, x) in &u.nicht_abgegeben {
                let (en, de) = faellig(m);
                p.posten.push(tx(
                    ctx,
                    format!("{m}: not transmitted, due since {en}, Kennzahl 83 by the books {}. Transmit the Voranmeldung.", eur_en(*x)),
                    format!("{m}: nicht abgegeben, fällig seit {de}, Kennzahl 83 nach den Büchern {} Euro. Gib die Voranmeldung ab.", euro(*x)),
                ));
            }
            for (m, a, h) in &u.abweichend {
                p.posten.push(tx(
                    ctx,
                    format!("{m}: Kennzahl 83 transmitted {}, by today's books {}. A berichtigte Voranmeldung of this period or the annual return: which one is your decision.", eur_en(*a), eur_en(*h)),
                    format!("{m}: Kennzahl 83 übermittelt {} Euro, nach heutigem Buchungsstand {} Euro. Berichtigte Voranmeldung dieses Zeitraums oder Jahreserklärung: Welche, entscheidest du.", euro(*a), euro(*h)),
                ));
            }
            for (m, x) in &u.ohne_zahlung {
                let (en, de) = if m == "sondervorauszahlung" {
                    ("Sondervorauszahlung".to_string(), "Sondervorauszahlung".to_string())
                } else {
                    (m.clone(), m.clone())
                };
                p.posten.push(tx(
                    ctx,
                    format!("{en}: {} due before the Stichtag without a payment booked. Book the payment made, or confirm it as an unpaid Vorauszahlung; it stays due on its own day.", eur_en(*x)),
                    format!("{de}: {} Euro vor dem Stichtag fällig, ohne gebuchte Zahlung. Buche die geleistete Zahlung oder bestätige sie als rückständige Vorauszahlung; sie bleibt zu ihrem eigenen Termin fällig.", euro(*x)),
                ));
            }
            if u.erstattung {
                p.posten.push(tx(
                    ctx,
                    "A Voranmeldung of the year shows a refund. Whether it was paid out by the Stichtag, Decuma does not check here: compare it with the bank statement; if it is still open, confirm the close with that reason.",
                    "Eine Voranmeldung des Jahres ergibt eine Erstattung. Ob sie am Stichtag ausgezahlt war, prüft Decuma hier nicht: Gleiche sie mit dem Kontoauszug ab; ist sie noch offen, bestätige den Abschluss mit diesem Grund.",
                ));
            }
            if !u.stimmt {
                p.naechster_schritt = Some(tx(
                    ctx,
                    "Clarify each listed item; a difference is never booked away.",
                    "Kläre jeden genannten Posten; eine Differenz wird nie ausgebucht.",
                ));
            }
            out.push(p);
        }
    }
    // Umsatzsteuer nicht fällig (Istversteuerung) against the tax of the open Ist Forderungen (kb
    // jahresabschluss/abschlussbuchungen.md, Abschnitt 8, Istversteuerung Nummer 3), tolerance zero.
    {
        let konten: Vec<(String, Betrag)> = decuma_buchhaltung::journal::nicht_faellig(&j.plan)
            .into_keys()
            .map(|k| {
                let s = -salden.get(&k).copied().unwrap_or_default();
                (k, s)
            })
            .collect();
        let offen = decuma_buchhaltung::nicht_faellig::offen(ctx, j.stichtag).await?;
        let je = pruefen::nicht_faellig(
            &konten,
            &offen.iter().map(|o| (o.konto.clone(), o.steuer)).collect::<Vec<_>>(),
        );
        if !je.is_empty() {
            let (k, f): (Betrag, Betrag) = je
                .iter()
                .fold((Betrag::ZERO, Betrag::ZERO), |x, y| (x.0 + y.1, x.1 + y.2));
            let stimmt = je.iter().all(|x| x.1 == x.2);
            let mut p = neu(
                ctx,
                "umsatzsteuer_nicht_faellig",
                !stimmt,
                false,
                format!(
                    "Umsatzsteuer nicht fällig (Istversteuerung): Konten {}, tax of the unpaid Rechnungen {}; difference {}.",
                    eur_en(k),
                    eur_en(f),
                    eur_en(k - f)
                ),
                format!(
                    "Umsatzsteuer nicht fällig (Istversteuerung): Konten {} Euro, Steuer der unbezahlten Rechnungen {} Euro; Differenz {} Euro.",
                    euro(k),
                    euro(f),
                    euro(k - f)
                ),
                Some(k - f),
                "#/steuern",
            );
            for o in &offen {
                p.posten.push(tx(
                    ctx,
                    format!(
                        "Buchung {} of {} ({}): tax not yet due {} (Konto {}){}.",
                        o.nummer,
                        o.datum,
                        o.text,
                        eur_en(o.steuer),
                        o.konto,
                        if o.auf_umsatzsteuerkonto {
                            ", still on the Umsatzsteuer Konto"
                        } else {
                            ""
                        }
                    ),
                    format!(
                        "Buchung {} vom {} ({}): Steuer noch nicht fällig {} Euro (Konto {}){}.",
                        o.nummer,
                        ctx.sprache.tag(o.datum),
                        o.text,
                        euro(o.steuer),
                        o.konto,
                        if o.auf_umsatzsteuerkonto {
                            ", noch auf dem Umsatzsteuerkonto"
                        } else {
                            ""
                        }
                    ),
                ));
            }
            if !stimmt {
                p.naechster_schritt = Some(if offen.iter().any(|o| o.auf_umsatzsteuerkonto) {
                    tx(
                        ctx,
                        "Move the tax of the unpaid Rechnungen to „Umsatzsteuer nicht fällig“ (umsatzsteuer.reclassify_not_due), then clarify what is left.",
                        "Buche die Steuer der unbezahlten Rechnungen auf „Umsatzsteuer nicht fällig“ um und kläre, was danach bleibt.",
                    )
                } else {
                    tx(
                        ctx,
                        "Clarify each listed item; a difference is never booked away.",
                        "Kläre jeden genannten Posten; eine Differenz wird nie ausgebucht.",
                    )
                });
            }
            out.push(p);
        }
    }
    // Umsatzsteuer-Verprobung per Steuerschlüssel: the tax of the year against its base. The
    // Umsatzsteuer of a key, or where it has none its Vorsteuer (deductible or not); compared by
    // amount, since base and tax of an input key or of reverse charge sit on different sides.
    let ver: Vec<(String, Betrag, Betrag, Betrag, i64)> = sqlx::query_as(
        "select l.steuerschluessel,
                coalesce(sum(case when l.rolle = 'basis' then case when l.seite = 'haben' then l.betrag else -l.betrag end end), 0),
                coalesce(sum(case when l.rolle = 'steuer' then case when l.seite = 'haben' then l.betrag else -l.betrag end end), 0),
                coalesce(sum(case when l.rolle in ('vorsteuer', 'nicht_abziehbar') then case when l.seite = 'soll' then l.betrag else -l.betrag end end), 0),
                count(distinct l.buchung_id)
         from buchungszeile l join buchung b on b.id = l.buchung_id
         where b.betrieb_id = $1 and b.datum between $2 and $3 and l.steuerschluessel is not null group by 1",
    )
    .bind(j.betrieb)
    .bind(j.beginn)
    .bind(j.stichtag)
    .fetch_all(ctx.db())
    .await?;
    for (key, basis, steuer, vorsteuer, n) in ver {
        let Ok(r) = j.plan.regel(&key) else { continue };
        let Some(satz) = r.satz else { continue };
        let name = r.bezeichnung.clone();
        let (basis, steuer) = (basis.abs(), if steuer.is_zero() { vorsteuer } else { steuer }.abs());
        if steuer.is_zero() && satz.is_zero() {
            continue;
        }
        let soll = (basis * satz / Betrag::ONE_HUNDRED).round_dp(2);
        let d = steuer - soll;
        // Rounding per Buchung moves at most half a cent each.
        let rundung = Betrag::new(5, 3) * Betrag::from(n);
        let mut p = neu(
            ctx,
            "verprobung",
            d.abs() > rundung,
            !d.is_zero(),
            format!(
                "Umsatzsteuer {name}: base {} at {} percent gives {}, the Konten show {}; difference {}.",
                eur_en(basis),
                satz.normalize(),
                eur_en(soll),
                eur_en(steuer),
                eur_en(d)
            ),
            format!(
                "Umsatzsteuer {name}: Bemessungsgrundlage {} Euro zu {} Prozent ergibt {} Euro, die Konten zeigen {} Euro; Differenz {} Euro.",
                euro(basis),
                satz.normalize().to_string().replace('.', ","),
                euro(soll),
                euro(steuer),
                euro(d)
            ),
            Some(d),
            "#/steuern",
        );
        p.steuerschluessel = Some(key.clone());
        if d.abs() > rundung {
            p.naechster_schritt = Some(tx(
                ctx,
                format!("Find the Buchungen with „{name}“ whose tax does not match their base."),
                format!("Suche die Buchungen mit „{name}“, deren Steuer nicht zur Bemessungsgrundlage passt."),
            ));
        }
        out.push(p);
    }
    Ok(out)
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "AbschlussVorschlag")]
pub struct Vorschlag {
    pub schluessel: String,
    pub nr: u32,
    #[serde(rename = "kind")]
    pub art: Art,
    #[serde(rename = "title")]
    pub titel: String,
    #[serde(rename = "invoice")]
    pub rechnung: Vec<String>,
    #[serde(rename = "rows")]
    pub zeilen: Vec<BZeile>,
    pub norm: String,
    /// What the person still has to give (none when the entry can be posted).
    pub eingabe: Option<String>,
    /// The Angabe that answers `eingabe`, when it is one of closing.set_input.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "question")]
    pub frage: Option<Angabefrage>,
    #[serde(rename = "markers")]
    pub markierungen: Vec<Markierung>,
    pub vorlaeufig: bool,
    /// vorgeschlagen, gebucht, abgelehnt, ueberholt (posted, recomputed differently), frage.
    #[serde(rename = "state")]
    pub zustand: String,
    pub buchung_id: Option<Uuid>,
    #[serde(rename = "difference")]
    pub differenz: Option<Betrag>,
}

/// The key and field of closing.set_input that answer an entry, and a proposal from the previous year's
/// return computed in Decuma (`vorschlag`): shown to be confirmed, never used before it is given.
#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct Angabefrage {
    pub schluessel: String,
    pub feld: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "proposal")]
    pub vorschlag: Option<Betrag>,
}

struct Gebucht {
    id: Uuid,
    buchung: Uuid,
    zeilen: Vec<BZeile>,
}

async fn gebuchte(ctx: &mut Ctx, j: &Jahr) -> Result<BTreeMap<String, Gebucht>, Error> {
    let rows: Vec<(Uuid, String, Uuid, Value)> = sqlx::query_as(
        "select id, schluessel, buchung_id, zeilen from abschlussbuchung a where betrieb_id = $1 and jahr = $2
           and not exists (select 1 from abschlussbuchung x where x.ersetzt = a.id)",
    )
    .bind(j.betrieb)
    .bind(j.jahr)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, s, buchung, z)| {
            (
                s,
                Gebucht {
                    id,
                    buchung,
                    zeilen: serde_json::from_value(z).unwrap_or_default(),
                },
            )
        })
        .collect())
}

fn summe(z: &[BZeile]) -> Betrag {
    z.iter().filter(|l| l.seite == "soll").map(|l| l.betrag).sum()
}

fn anwenden(salden: &mut BTreeMap<String, Betrag>, z: &[BZeile], vorzeichen: Betrag) {
    for l in z {
        let v = if l.seite == "soll" { l.betrag } else { -l.betrag };
        *salden.entry(l.konto.clone()).or_insert(Betrag::ZERO) += v * vorzeichen;
    }
}

fn bezahlt_vor(z: &[BZeile]) -> bool {
    !z.is_empty()
}

/// Every entry of the year in the order of the kb, computed on every read; nothing is stored until
/// posted. `salden_danach` gets the balances with every postable entry applied (the preview).
pub async fn vorschlaege(
    ctx: &mut Ctx,
    j: &Jahr,
    b: &Basis,
) -> Result<(Vec<Vorschlag>, BTreeMap<String, Betrag>), Error> {
    let gebucht = gebuchte(ctx, j).await?;
    let mut posted_salden = b.salden_bis(j.stichtag);
    let mut v: Vec<Vorschlag> = vec![];
    let neu = |schluessel: &str, nr: u32, art: Art, titel: String, norm: &str| Vorschlag {
        schluessel: schluessel.into(),
        nr,
        art,
        titel,
        rechnung: vec![],
        zeilen: vec![],
        norm: norm.into(),
        eingabe: None,
        frage: None,
        markierungen: vec![],
        vorlaeufig: false,
        zustand: "vorgeschlagen".into(),
        buchung_id: None,
        differenz: None,
    };
    // 2. Abschreibungen, GWG, Sammelposten from the Anlagenverzeichnis.
    let alle = anlagen(ctx, j.betrieb).await?;
    let mut afa_z = vec![];
    let mut gwg_z = vec![];
    let mut pool_z = vec![];
    let mut afa_r = vec![];
    for a in &alle {
        let x = a.anlage.afa(j.jahr, &j.r, j.wj_monat, j.grenzen.rundung);
        if x.is_zero() {
            continue;
        }
        match a.anlage.behandlung() {
            Behandlung::Gwg => gwg_z.extend(buchungen::aufwand_an(&j.k("6260")?, &a.anlage.konto, x)),
            Behandlung::Sammelposten => pool_z.extend(buchungen::aufwand_an(&j.k("6264")?, &a.anlage.konto, x)),
            _ => {
                let aufwand = match &a.anlage.afa_konto {
                    Some(k) => k.clone(),
                    None => j.k(&j.r.konten.abschreibung_sachanlagen)?,
                };
                afa_z.extend(buchungen::aufwand_an(&aufwand, &a.anlage.konto, x));
                let zw = if afa::wj_jahr(a.anlage.lieferung, j.wj_monat) == j.jahr {
                    12 - (a.anlage.lieferung.format("%m").to_string().parse::<u32>().unwrap() + 12 - j.wj_monat) % 12
                } else {
                    12
                };
                afa_r.push(buchungen::afa_rechnung(
                    &a.anlage.bezeichnung,
                    a.anlage.anschaffungskosten,
                    a.anlage.jahre.unwrap_or(1),
                    zw,
                    x,
                ));
            }
        }
    }
    let zusammen = |z: Vec<BZeile>| -> Vec<BZeile> {
        let mut m: BTreeMap<(String, String), Betrag> = BTreeMap::new();
        for l in z {
            *m.entry((l.seite.clone(), l.konto.clone())).or_default() += l.betrag;
        }
        let mut out: Vec<BZeile> = m
            .into_iter()
            .map(|((seite, konto), betrag)| BZeile { konto, seite, betrag })
            .collect();
        out.sort_by_key(|l| l.seite != "soll");
        out
    };
    for (s, z, en, de, norm) in [
        (
            "abschreibung",
            afa_z,
            "Abschreibung of the Anlagen",
            "Abschreibung der Anlagen",
            "§ 253 Abs. 3 HGB; § 7 Abs. 1 EStG",
        ),
        (
            "gwg",
            gwg_z,
            "Sofortabzug of the geringwertige Wirtschaftsgüter",
            "Sofortabzug der geringwertigen Wirtschaftsgüter",
            "§ 6 Abs. 2 EStG",
        ),
        (
            "sammelposten",
            pool_z,
            "Yearly fifth of the Sammelposten",
            "Jährliches Fünftel der Sammelposten",
            "§ 6 Abs. 2a EStG",
        ),
    ] {
        if z.is_empty() && !gebucht.contains_key(s) {
            continue;
        }
        let mut x = neu(s, v.len() as u32 + 1, Art::Berechnet, tx(ctx, en, de), norm);
        x.zeilen = zusammen(z);
        if s == "abschreibung" {
            x.rechnung = afa_r.clone();
        }
        v.push(x);
    }
    // 3. Rechnungsabgrenzung: the person gives the Beleg's amount and Leistungszeitraum.
    let raps: Vec<(String, Value)> = sqlx::query_as(
        "select distinct on (schluessel) schluessel, wert from abschluss_angabe where betrieb_id = $1 and jahr = $2 and schluessel like 'rechnungsabgrenzung_%'
         order by schluessel, nr desc",
    )
    .bind(j.betrieb)
    .bind(j.jahr)
    .fetch_all(ctx.db())
    .await?;
    let klein: Betrag =
        j.r.eintraege
            .iter()
            .find(|e| e["schluessel"] == "rechnungsabgrenzung_kleinbetrag")
            .and_then(|e| e["betrag"].as_str())
            .and_then(|x| x.parse().ok())
            .unwrap_or_default();
    for (s, w) in raps {
        let mut x = neu(
            &s,
            v.len() as u32 + 1,
            Art::Berechnet,
            tx(ctx, "Aktive Rechnungsabgrenzung", "Aktive Rechnungsabgrenzung"),
            "§ 250 Abs. 1 HGB; § 5 Abs. 5 EStG",
        );
        let d = |k: &str| w[k].as_str().and_then(|t| t.parse::<NaiveDate>().ok());
        let netto = w["netto"].as_str().and_then(|t| t.parse::<Betrag>().ok());
        match (netto, d("von"), d("bis"), w["konto"].as_str()) {
            (Some(n), Some(von), Some(bis), Some(konto)) => {
                if let Some((nach, ges, betrag)) = buchungen::rechnungsabgrenzung(n, von, bis, j.stichtag) {
                    x.zeilen = vec![
                        buchungen::soll(&j.k(&j.r.konten.rechnungsabgrenzung_aktiv)?, betrag),
                        buchungen::haben(konto, betrag),
                    ];
                    x.rechnung = vec![format!("{} x {nach}/{ges} = {}", euro(n), euro(betrag))];
                    if n <= klein {
                        x.markierungen.push(Markierung::VerzichtKleinbetrag);
                    }
                }
            }
            _ => {
                x.art = Art::Gefragt;
                x.eingabe = Some(tx(
                    ctx,
                    "the Leistungszeitraum of the Beleg (von, bis), its net amount and Konto",
                    "der Leistungszeitraum des Belegs (von, bis), sein Nettobetrag und Konto",
                ));
            }
        }
        v.push(x);
    }
    // 4. Rückstellungen: one question per kind the Kontenrahmen provides; never a suggested amount.
    for art in j.r.rueckstellungen.clone() {
        let mut x = neu(
            &art.schluessel,
            v.len() as u32 + 1,
            Art::Gefragt,
            art.bezeichnung.clone(),
            "§ 249 Abs. 1 Satz 1, § 253 Abs. 1 Satz 2 HGB",
        );
        let vorjahr = salden_vorjahr(b, &j.k(&art.rueckstellung).unwrap_or_default());
        x.rechnung = vec![tx(
            ctx,
            format!("previous year {vorjahr}"),
            format!("Vorjahr {} Euro", euro(vorjahr)),
        )];
        match angabe(ctx, j, &art.schluessel)
            .await?
            .and_then(|w| w["betrag"].as_str().and_then(|t| t.parse::<Betrag>().ok()))
        {
            Some(n) if n > Betrag::ZERO => {
                x.zeilen = buchungen::aufwand_an(&j.k(&art.aufwand)?, &j.k(&art.rueckstellung)?, n)
            }
            _ => x.eingabe = Some(tx(ctx, "the amount (your estimate)", "der Betrag (deine Schätzung)")),
        }
        v.push(x);
    }
    // 5. Forderungsbewertung and 6. Bestände: questions of judgement, never an amount.
    let mut f = neu(
        "forderungsbewertung",
        v.len() as u32 + 1,
        Art::Markiert,
        tx(ctx, "Valuation of the receivables", "Bewertung der Forderungen"),
        "§ 252 Abs. 1 Nr. 3 und 4, § 253 Abs. 4 HGB",
    );
    {
        let op = decuma_auswertung::forderungen(ctx, j.stichtag).await?;
        f.rechnung = op
            .liste
            .zeilen
            .iter()
            .filter(|p| p.alter_tage > 90 && p.zustand == "offen")
            .map(|p| format!("{} {} ({} Tage)", p.text, euro(p.rest), p.alter_tage))
            .collect();
    }
    f.markierungen.push(Markierung::Forderungsbewertung);
    v.push(f);
    // The Einzelwertberichtigung the person decides (verdict 1): on the net amount, no tax correction
    // before the receivable is uncollectable.
    if let Some(n) = angabe(ctx, j, "einzelwertberichtigung")
        .await?
        .and_then(|w| w["betrag"].as_str().and_then(|t| t.parse::<Betrag>().ok()))
        .filter(|n| *n > Betrag::ZERO)
    {
        let mut x = neu(
            "einzelwertberichtigung",
            v.len() as u32 + 1,
            Art::Gefragt,
            tx(
                ctx,
                "Einzelwertberichtigung of receivables",
                "Einzelwertberichtigung auf Forderungen",
            ),
            "§ 253 Abs. 4 HGB",
        );
        x.zeilen = buchungen::aufwand_an(
            &j.k(&j.r.konten.einzelwertberichtigung_bildung)?,
            &j.k(&j.r.konten.einzelwertberichtigung)?,
            n,
        );
        v.push(x);
    }
    let mut bst = neu(
        "bestaende",
        v.len() as u32 + 1,
        Art::Markiert,
        tx(
            ctx,
            "Inventories and unfinished services",
            "Bestände und unfertige Leistungen",
        ),
        "§ 240 Abs. 2 HGB",
    );
    bst.markierungen.push(Markierung::Bestaende);
    v.push(bst);
    // 7. Interest of the loans from their terms.
    #[allow(clippy::type_complexity)]
    let dl: Vec<(Uuid, String, String, Betrag, Betrag, NaiveDate, NaiveDate, bool)> = sqlx::query_as(
        "select id, konto, bezeichnung, betrag, zins_prozent, beginn, ende, gesellschafter from darlehen where betrieb_id = $1 order by angelegt_am",
    )
    .bind(j.betrieb)
    .fetch_all(ctx.db())
    .await?;
    for (id, konto, bez, betrag, zins, beginn, ende, ges) in dl {
        if ende < j.beginn || beginn > j.stichtag || zins.is_zero() {
            continue;
        }
        let s = format!("zinsen_{}", id.simple());
        let mut x = neu(
            &s,
            v.len() as u32 + 1,
            Art::Berechnet,
            tx(ctx, format!("Interest {bez}"), format!("Zinsen {bez}")),
            "§ 252 Abs. 1 Nr. 5 HGB",
        );
        if ges {
            x.markierungen.push(Markierung::Fremdueblichkeit);
        }
        if beginn <= j.beginn && ende >= j.stichtag {
            let z = buchungen::zinsen(betrag, zins);
            x.zeilen = buchungen::aufwand_an(&j.k(&j.r.konten.zinsaufwand_darlehen)?, &konto, z);
            x.rechnung = vec![format!("{} x {zins} % = {}", euro(betrag), euro(z))];
        } else {
            x.art = Art::Gefragt;
            x.eingabe = Some(tx(
                ctx,
                "the interest of the part of the year (the loan began or ended in it)",
                "die Zinsen des Teiljahres (das Darlehen begann oder endete im Jahr)",
            ));
            if let Some(n) = angabe(ctx, j, &s)
                .await?
                .and_then(|w| w["betrag"].as_str().and_then(|t| t.parse::<Betrag>().ok()))
            {
                x.zeilen = buchungen::aufwand_an(&j.k(&j.r.konten.zinsaufwand_darlehen)?, &konto, n);
                x.eingabe = None;
            }
        }
        v.push(x);
    }
    // Bankkonten in another currency: the conversion at the Stichtag, confirmed by a person (kb
    // umsatzsteuer/waehrungsumrechnung.md, "Bankkonto in fremder Währung", Regel Nr. 6 and 7).
    let fremd: Vec<(Uuid, String, String, String, Betrag, Option<Betrag>)> = sqlx::query_as(
        "select id, name, konto, waehrung, anfangssaldo, anfangssaldo_eur from bankkonto where betrieb_id = $1 and waehrung <> 'EUR' and eroeffnet_am <= $2 order by name",
    )
    .bind(j.betrieb)
    .bind(j.stichtag)
    .fetch_all(ctx.db())
    .await?;
    for (id, name, konto, w, anfang, anfang_eur) in fremd {
        let (bestand, saldo_eur) = waehrung_salden(ctx, j, id, &konto, anfang, anfang_eur).await?;
        let schluessel = format!("waehrung_{id}");
        let mut x = neu(
            &schluessel,
            v.len() as u32 + 1,
            Art::Berechnet,
            tx(
                ctx,
                format!("Conversion at the Stichtag: {name}"),
                format!("Umrechnung zum Abschlussstichtag: {name}"),
            ),
            "§ 256a HGB; § 277 Abs. 5 Satz 2 HGB",
        );
        match decuma_buchhaltung::waehrung::referenzkurs(ctx, &w, j.stichtag).await? {
            Some((tag, kurs, _)) => {
                let (wert, zeilen, gewinn) =
                    buchungen::waehrung_bewertung(bestand, kurs, saldo_eur, &konto, &j.k("4840")?, &j.k("6880")?);
                if zeilen.is_empty() && !gebucht.contains_key(&schluessel) {
                    continue;
                }
                x.rechnung = vec![
                    format!("{} {w} / {} ({}) = {}", bestand, kurs.normalize(), tag, euro(wert)),
                    format!("{} - {} = {}", euro(wert), euro(saldo_eur), euro(wert - saldo_eur)),
                ];
                x.zeilen = zeilen;
                if gewinn {
                    x.markierungen.push(Markierung::SteuerbilanzWaehrung);
                }
            }
            None => {
                x.art = Art::Gefragt;
                x.eingabe = Some(tx(
                    ctx,
                    format!(
                        "the reference rate of {w} on the Stichtag is not available yet: record it from the ECB's publication or the bank's notice (reference_rate.record)"
                    ),
                    format!(
                        "Der Tageskurs für {w} zum Abschlussstichtag liegt noch nicht vor: Erfasse ihn aus der Veröffentlichung der EZB oder der Mitteilung der Bank."
                    ),
                ));
            }
        }
        v.push(x);
    }
    // Every entry before the taxes applied to the balances (posted ones are in them already).
    for x in v.iter_mut() {
        if let Some(g) = gebucht.get(&x.schluessel) {
            x.buchung_id = Some(g.buchung);
            if g.zeilen != x.zeilen {
                x.zustand = "ueberholt".into();
                x.differenz = Some(summe(&x.zeilen) - summe(&g.zeilen));
            } else {
                x.zustand = "gebucht".into();
            }
        } else if angabe(ctx, j, &format!("verzicht_{}", x.schluessel)).await?.is_some() {
            x.zustand = "abgelehnt".into();
        } else if x.eingabe.is_some() && x.art != Art::Markiert {
            x.zustand = "frage".into();
        }
    }
    let mut salden = posted_salden.clone();
    for x in v
        .iter()
        .filter(|x| x.zustand == "vorgeschlagen" && bezahlt_vor(&x.zeilen))
    {
        anwenden(&mut salden, &x.zeilen, Betrag::ONE);
    }
    // 8. Closing of the Umsatzsteuer Konten onto the Konto of the year.
    let ziel = j.k(&j.r.konten.umsatzsteuer_jahr)?;
    let ust: Vec<(String, Betrag)> = j
        .plan
        .konten
        .values()
        .filter(|k| k.art == "steuer" && k.seitenwechsel.as_deref() == Some("saldiert_finanzamt") && k.nummer != ziel)
        .filter_map(|k| salden.get(&k.nummer).map(|s| (k.nummer.clone(), *s)))
        .collect();
    let (z, rest) = buchungen::umsatzsteuer_abschluss(&ust, &ziel);
    let mut u = neu(
        "umsatzsteuer",
        v.len() as u32 + 1,
        Art::Berechnet,
        tx(
            ctx,
            "Closing of the Umsatzsteuer Konten",
            "Abschluss der Umsatzsteuerkonten",
        ),
        "§ 16 Abs. 1 und 2, § 18 Abs. 3 UStG",
    );
    u.zeilen = z;
    u.rechnung = vec![tx(
        ctx,
        format!("remaining debt {rest}"),
        format!("Restschuld {} Euro", euro(rest)),
    )];
    if let Some(g) = gebucht.get("umsatzsteuer") {
        // Posted: the balances already hold it; recomputed against what was posted.
        let mut ohne = salden.clone();
        anwenden(&mut ohne, &g.zeilen, -Betrag::ONE);
        let ust: Vec<(String, Betrag)> = ust
            .iter()
            .map(|(k, _)| (k.clone(), ohne.get(k).copied().unwrap_or_default()))
            .collect();
        u.zeilen = buchungen::umsatzsteuer_abschluss(&ust, &ziel).0;
        u.buchung_id = Some(g.buchung);
        u.zustand = if u.zeilen == g.zeilen { "gebucht" } else { "ueberholt" }.into();
    } else if !u.zeilen.is_empty() {
        anwenden(&mut salden, &u.zeilen, Betrag::ONE);
    }
    if !u.zeilen.is_empty() || u.zustand != "vorgeschlagen" {
        v.push(u);
    }
    // 9. Steuerrückstellungen last, provisional until every other entry is posted or declined.
    let steuern_k = [
        (
            &j.r.konten.gewerbesteuer,
            &j.r.konten.gewerbesteuer_rueckstellung,
            "gewerbesteuer",
            "Gewerbesteuerrückstellung",
        ),
        (
            &j.r.konten.koerperschaftsteuer,
            &j.r.konten.koerperschaftsteuer_rueckstellung,
            "koerperschaftsteuer",
            "Körperschaftsteuerrückstellung",
        ),
        (
            &j.r.konten.solidaritaetszuschlag,
            &j.r.konten.solidaritaetszuschlag_rueckstellung,
            "solidaritaetszuschlag",
            "Rückstellung Solidaritätszuschlag",
        ),
    ];
    let mut ohne_steuer = salden.clone();
    for (_, _, s, _) in &steuern_k {
        if let Some(g) = gebucht.get(*s) {
            anwenden(&mut ohne_steuer, &g.zeilen, -Betrag::ONE);
        }
    }
    let e = vor_ertragsteuern(j, &ohne_steuer);
    let vz = |skr04: &str| -> Betrag {
        j.k(skr04)
            .ok()
            .and_then(|k| ohne_steuer.get(&k).copied())
            .unwrap_or_default()
    };
    let hebesatz = angabe(ctx, j, "hebesatz")
        .await?
        .and_then(|w| w["prozent"].as_str().and_then(|t| t.parse::<Betrag>().ok()));
    // The loss carried forward of the last Feststellungsbescheid (kb koerperschaftsteuer-erklaerung.md,
    // R 7.1 Nr. 41; gewerbesteuer-erklaerung.md, Rechenweg Nr. 5): asked, never assumed 0, except in
    // the year the company was founded (no earlier year has a loss).
    let (vk, vg) = verlustvortraege(ctx, j).await?;
    let erg = steuern::berechnen(
        &Eingaben {
            ergebnis_vor_ertragsteuern: e,
            hebesatz,
            vorauszahlungen: Vorauszahlungen {
                koerperschaftsteuer: vz(&j.r.konten.koerperschaftsteuer),
                solidaritaetszuschlag: vz(&j.r.konten.solidaritaetszuschlag),
                gewerbesteuer: vz(&j.r.konten.gewerbesteuer),
            },
            verlustvortrag: vk,
            fehlbetrag: vg,
            ..Default::default()
        },
        &j.r.saetze,
    );
    let mut vorjahr = None;
    let vorlaeufig = v
        .iter()
        .any(|x| x.art != Art::Markiert && !matches!(x.zustand.as_str(), "gebucht" | "abgelehnt"));
    for (aufwand, rueck, s, de) in steuern_k {
        let mut x = neu(
            s,
            v.len() as u32 + 1,
            Art::Gefragt,
            tx(ctx, de, de),
            "§ 249 Abs. 1 Satz 1 HGB; § 23 KStG; SolzG; §§ 11, 16 GewStG",
        );
        x.vorlaeufig = vorlaeufig;
        let betrag = match s {
            "gewerbesteuer" => erg.rueckstellung_gewerbesteuer,
            "koerperschaftsteuer" => erg.rueckstellung_koerperschaftsteuer,
            _ => erg.rueckstellung_solidaritaetszuschlag,
        };
        match betrag {
            None if s == "gewerbesteuer" && erg.gewerbesteuer.is_some() => {
                x.eingabe = Some(tx(
                    ctx,
                    "the Hebesatz of the Gemeinde for the year (closing.set_input hebesatz)",
                    "der Hebesatz der Gemeinde für das Jahr",
                ));
                x.frage = Some(Angabefrage {
                    schluessel: "hebesatz".into(),
                    feld: "prozent".into(),
                    vorschlag: None,
                });
                if let Some(g) = &erg.gewerbesteuer {
                    x.rechnung = vec![format!("Steuermessbetrag {}", euro(g.steuermessbetrag))];
                }
            }
            None => {
                if vorjahr.is_none() {
                    vorjahr = Some(vortrag_aus_vorjahr(ctx, j).await?);
                }
                let (k, g) = vorjahr.unwrap_or_default();
                let (schluessel, en, de, vorschlag) = if s == "gewerbesteuer" {
                    (
                        "verlustvortrag_gewerbesteuer",
                        "the Gewerbeverlust carried forward",
                        "der vortragsfähige Gewerbeverlust",
                        g,
                    )
                } else {
                    (
                        "verlustvortrag_koerperschaftsteuer",
                        "the remaining loss carried forward of the Körperschaftsteuer",
                        "der verbleibende Verlustvortrag zur Körperschaftsteuer",
                        k,
                    )
                };
                let aus_buechern = vorschlag.map_or((String::new(), String::new()), |v| {
                    (
                        format!(
                            "; from your return of {} in Decuma: {}, confirm it or give the figure of the Bescheid",
                            j.jahr - 1,
                            euro(v)
                        ),
                        format!(
                            "; aus deiner Erklärung {} in Decuma: {} Euro, bestätige ihn oder gib den Betrag des Bescheids an",
                            j.jahr - 1,
                            euro(v)
                        ),
                    )
                });
                x.eingabe = Some(tx(
                    ctx,
                    format!(
                        "{en} in the last Feststellungsbescheid, 0 if none was issued (closing.set_input {schluessel}){}",
                        aus_buechern.0
                    ),
                    format!(
                        "{de} laut letztem Feststellungsbescheid, 0, wenn keiner festgestellt ist{}",
                        aus_buechern.1
                    ),
                ));
                x.frage = Some(Angabefrage {
                    schluessel: schluessel.into(),
                    feld: "betrag".into(),
                    vorschlag,
                });
            }
            // A claim instead of a provision: shown, its Konto is to be confirmed (not posted here).
            // A refund claim per tax, never netted with another tax's provision (verdict 4): KSt
            // 1450, GewSt 1435; the Solidaritätszuschlag has no Konto in the lists, its posting waits
            // for the Konto the person names.
            Some(n) if n < Betrag::ZERO => {
                let forderung = match s {
                    "gewerbesteuer" => Some(&j.r.konten.erstattung_gewerbesteuer),
                    "koerperschaftsteuer" => Some(&j.r.konten.erstattung_koerperschaftsteuer),
                    _ => None,
                };
                match forderung {
                    Some(f) => x.zeilen = vec![buchungen::soll(&j.k(f)?, -n), buchungen::haben(&j.k(aufwand)?, -n)],
                    None => {
                        x.eingabe = Some(tx(
                            ctx,
                            format!("a claim of {} against the Finanzamt: name the Konto you book it on", -n),
                            format!(
                                "ein Erstattungsanspruch von {} Euro: Nenne das Konto, auf das du ihn buchst",
                                euro(-n)
                            ),
                        ))
                    }
                }
            }
            // Nothing to book and nothing posted: no entry (a loss year, or the prepayments cover the tax).
            Some(n) if n.is_zero() && !gebucht.contains_key(s) => continue,
            Some(n) => {
                x.zeilen = buchungen::aufwand_an(&j.k(aufwand)?, &j.k(rueck)?, n);
                x.rechnung = vec![format!(
                    "{} - {} = {}",
                    euro(n + vz(aufwand)),
                    euro(vz(aufwand)),
                    euro(n)
                )];
            }
        }
        if let Some(g) = gebucht.get(s) {
            x.buchung_id = Some(g.buchung);
            x.zustand = if g.zeilen == x.zeilen { "gebucht" } else { "ueberholt" }.into();
            x.differenz = (g.zeilen != x.zeilen).then(|| summe(&x.zeilen) - summe(&g.zeilen));
        } else if angabe(ctx, j, &format!("verzicht_{s}")).await?.is_some() {
            // Declined like any other entry (a loss year has no provision to post).
            x.zustand = "abgelehnt".into();
        } else if x.eingabe.is_some() {
            x.zustand = "frage".into();
        } else {
            anwenden(&mut salden, &x.zeilen, Betrag::ONE);
        }
        v.push(x);
    }
    // 10. The statutory reserve of a UG (haftungsbeschränkt), after the taxes: it is a quarter of the
    // final Jahresüberschuss (§ 5a Abs. 3 GmbHG) and never changes the result or the provisions.
    let ug = sqlx::query_scalar::<_, Option<String>>("select rechtsform from mandant")
        .fetch_one(ctx.db())
        .await?
        .as_deref()
        == Some("ug");
    if ug {
        let fertig = v
            .iter()
            .all(|x| x.art == Art::Markiert || matches!(x.zustand.as_str(), "gebucht" | "abgelehnt"));
        let lesart = angabe(ctx, j, "ug_verlustvortrag")
            .await?
            .and_then(|v| v["lesart"].as_str().map(String::from));
        for x in ug_vorschlaege(ctx, j, b, &gebucht, fertig, v.len() as u32 + 1, lesart)? {
            v.push(x);
        }
    }
    posted_salden.clear();
    Ok((v, salden))
}

/// The result before income taxes: the Erfolgskonten without the Steuern vom Einkommen und vom Ertrag.
fn vor_ertragsteuern(j: &Jahr, salden: &BTreeMap<String, Betrag>) -> Betrag {
    let mut e = Betrag::ZERO;
    for (k, s) in salden {
        let p = j
            .plan
            .konten
            .get(k)
            .and_then(|k| k.position.clone())
            .unwrap_or_default();
        if p.starts_with("guv.") && p != "guv.14" {
            e -= *s;
        }
    }
    e
}

/// The year was founded in itself (Angabe `vorjahr`).
async fn gegruendet(ctx: &mut Ctx, j: &Jahr) -> Result<bool, Error> {
    Ok(angabe(ctx, j, "vorjahr")
        .await?
        .and_then(|v| v["neugruendung"].as_bool())
        == Some(true))
}

/// The loss carried forward into the year, Körperschaftsteuer and Gewerbesteuer: the Angaben of the
/// last Feststellungsbescheid, or 0 in the year the company was founded; None while not answered.
async fn verlustvortraege(ctx: &mut Ctx, j: &Jahr) -> Result<(Option<Betrag>, Option<Betrag>), Error> {
    let g = gegruendet(ctx, j).await?;
    let mut v = [None, None];
    for (i, s) in ["verlustvortrag_koerperschaftsteuer", "verlustvortrag_gewerbesteuer"]
        .iter()
        .enumerate()
    {
        let bescheid = angabe(ctx, j, s)
            .await?
            .and_then(|w| w["betrag"].as_str().and_then(|t| t.parse::<Betrag>().ok()));
        v[i] = steuern::vortrag(g, bescheid, None).0;
    }
    Ok((v[0], v[1]))
}

/// The remaining loss carried forward of the previous year's returns as Decuma computed them, the
/// proposal for the Angabe ([`crate::VortragAusErklaerung`]); never used before it is confirmed.
async fn vortrag_aus_vorjahr(ctx: &mut Ctx, j: &Jahr) -> Result<(Option<Betrag>, Option<Betrag>), Error> {
    let Ok(f) = ctx.services.get::<crate::VortragAusErklaerung>() else {
        return Ok((None, None));
    };
    (f.0)(ctx, j.jahr - 1).await
}

/// The closing entries of the statutory reserve of a UG, `ug_gewinnvortrag` then `ug_ruecklage`. Both
/// read the books as posted (the entries themselves taken out, so a posted entry recomputes to
/// itself); while another closing entry is open the reserve is only announced, not computed.
fn ug_vorschlaege(
    ctx: &Ctx,
    j: &Jahr,
    b: &Basis,
    gebucht: &BTreeMap<String, Gebucht>,
    fertig: bool,
    nr: u32,
    lesart: Option<String>,
) -> Result<Vec<Vorschlag>, Error> {
    let u =
        j.r.eintraege
            .iter()
            .find(|e| e["schluessel"] == "ug_ruecklage")
            .ok_or_else(|| internal("rule data: ug_ruecklage"))?;
    let kk =
        |f: &str| -> Result<String, Error> { j.k(u[f].as_str().ok_or_else(|| internal(format!("rule data: {f}")))?) };
    let (vor_g, vor_v) = (
        j.k(&j.r.konten.ergebnisvortrag_gewinn)?,
        j.k(&j.r.konten.ergebnisvortrag_verlust)?,
    );
    let (einst, rueck, nach_g, nach_v) = (
        kk("einstellung_skr04")?,
        kk("ruecklage_skr04")?,
        kk("gewinnvortrag_umbuchung_skr04")?,
        kk("verlustvortrag_umbuchung_skr04")?,
    );
    let mut ohne = b.salden_bis(j.stichtag);
    for k in ["ug_gewinnvortrag", "ug_ruecklage"] {
        if let Some(g) = gebucht.get(k) {
            anwenden(&mut ohne, &g.zeilen, -Betrag::ONE);
        }
    }
    let jue: Betrag = b
        .zeilen
        .iter()
        .filter(|z| z.datum >= j.beginn && z.datum <= j.stichtag && b.erfolg(&z.konto))
        .map(|z| z.soll - z.haben)
        .sum::<Betrag>()
        * -Betrag::ONE;
    let gv = (-ohne.get(&vor_g).copied().unwrap_or_default()).max(Betrag::ZERO);
    let vv = ohne.get(&vor_v).copied().unwrap_or_default().max(Betrag::ZERO);
    // A Buchung of the year other than the Saldenvortrag (and the rebooking of the reserve itself)
    // that moved the Verlustvortrag vor Verwendung: the two readings differ, the person decides.
    let mut bewegt: Betrag = b
        .zeilen
        .iter()
        .filter(|z| z.konto == vor_v && z.datum >= j.beginn && z.datum <= j.stichtag && !z.eb && !z.sv)
        .map(|z| z.soll - z.haben)
        .sum();
    if let Some(g) = gebucht.get("ug_gewinnvortrag") {
        for l in g.zeilen.iter().filter(|l| l.konto == vor_v) {
            bewegt -= if l.seite == "soll" { l.betrag } else { -l.betrag };
        }
    }
    let vv_beginn = (vv - bewegt).max(Betrag::ZERO);
    let netto = |v: Betrag| (v - gv).max(Betrag::ZERO);
    let lesarten = buchungen::ug_lesarten(jue, netto(vv_beginn), netto(vv), j.r.rundung_viertel);
    let frage = match (&lesarten, lesart.as_deref()) {
        (Some((stichtag, beginn)), None) if fertig => Some(tx(
            ctx,
            format!(
                "The Verlustvortrag vor Verwendung was {} at the beginning of the year and is {} on the Stichtag: a Buchung other than the Saldenvortrag moved it. Read by the Stichtag the Einstellung is {}, read by the beginning of the year (the Ausgleich as an Entnahme of the year) {}. Which reading applies? (closing.set_input ug_verlustvortrag, lesart stichtag or jahresbeginn)",
                euro(vv_beginn),
                euro(vv),
                euro(*stichtag),
                euro(*beginn)
            ),
            format!(
                "Der Verlustvortrag vor Verwendung betrug zu Jahresbeginn {} und am Stichtag {}: Eine andere Buchung als der Saldenvortrag hat ihn bewegt. Nach dem Stand am Stichtag ist die Einstellung {}, nach dem Vortrag zu Jahresbeginn (der Ausgleich als Entnahme des Jahres) {}. Welche Lesart gilt?",
                euro(vv_beginn),
                euro(vv),
                euro(*stichtag),
                euro(*beginn)
            ),
        )),
        _ => None,
    };
    let vv_basis = if lesarten.is_some() && lesart.as_deref() == Some("jahresbeginn") {
        vv_beginn
    } else {
        vv
    };
    let (basis, rl) = buchungen::ug_ruecklage(jue, netto(vv_basis), j.r.rundung_viertel);
    let kn = buchungen::UgKonten {
        einstellung: &einst,
        ruecklage: &rueck,
        gewinnvortrag_vor: &vor_g,
        gewinnvortrag_nach: &nach_g,
        verlustvortrag_vor: &vor_v,
        verlustvortrag_nach: &nach_v,
    };
    let (vortrag_z, einstellung_z) = if frage.is_some() {
        (vec![], vec![])
    } else {
        buchungen::ug_buchungen(rl, gv, vv, &kn)
    };
    let mut out = vec![];
    for (schluessel, zeilen, titel, norm) in [
        (
            "ug_gewinnvortrag",
            vortrag_z,
            tx(
                ctx,
                "Rebooking of the Vortrag (UG)",
                "Umbuchung des Gewinn- und Verlustvortrags (UG)",
            ),
            "§ 268 Abs. 1 Satz 2, § 270 Abs. 2 HGB",
        ),
        (
            "ug_ruecklage",
            einstellung_z,
            tx(
                ctx,
                "Einstellung in the statutory reserve (UG)",
                "Einstellung in die gesetzliche Rücklage (UG)",
            ),
            "§ 5a Abs. 3 Satz 1 GmbHG; § 266 Abs. 3 A. III. 1., § 275 Abs. 4 HGB",
        ),
    ] {
        let mut x = Vorschlag {
            schluessel: schluessel.into(),
            nr: nr + out.len() as u32,
            art: Art::Berechnet,
            titel,
            rechnung: vec![],
            zeilen: if fertig || gebucht.contains_key(schluessel) {
                zeilen.clone()
            } else {
                vec![]
            },
            norm: norm.into(),
            eingabe: None,
            frage: None,
            markierungen: vec![],
            vorlaeufig: false,
            zustand: "vorgeschlagen".into(),
            buchung_id: None,
            differenz: None,
        };
        if schluessel == "ug_ruecklage" && frage.is_some() {
            x.zustand = "frage".into();
            x.eingabe = frage.clone();
        } else if schluessel == "ug_ruecklage" {
            x.rechnung = if fertig || gebucht.contains_key(schluessel) {
                vec![
                    format!("{} - {} = {}", euro(jue), euro(netto(vv_basis)), euro(basis)),
                    format!("{} / 4 = {}", euro(basis), euro(rl)),
                ]
            } else {
                vec![tx(
                    ctx,
                    "computed once the other closing entries are posted or declined",
                    "wird gerechnet, sobald die übrigen Abschlussbuchungen gebucht oder verworfen sind",
                )]
            };
        }
        match gebucht.get(schluessel) {
            Some(g) => {
                x.buchung_id = Some(g.buchung);
                x.zustand = if g.zeilen == x.zeilen { "gebucht" } else { "ueberholt" }.into();
                x.differenz = (g.zeilen != x.zeilen).then(|| summe(&x.zeilen) - summe(&g.zeilen));
            }
            // Nothing to book and nothing posted: no entry (base zero or below, ja-abschluss-026). While
            // the year is not final the reserve that is due is announced, not yet computed.
            None if zeilen.is_empty() && x.eingabe.is_none() => continue,
            None => {}
        }
        out.push(x);
    }
    Ok(out)
}

fn salden_vorjahr(b: &Basis, konto: &str) -> Betrag {
    b.v.map(|v| -b.salden_bis(v.bis).get(konto).copied().unwrap_or_default())
        .unwrap_or_default()
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Vorschlaege {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "proposals")]
    pub vorschlaege: Vec<Vorschlag>,
    #[serde(rename = "checks")]
    pub pruefungen: Vec<Pruefung>,
}

pub struct AbschlussVorschlaege;

impl Command for AbschlussVorschlaege {
    const NAME: &'static str = "closing.proposals";
    const DESCRIPTION: &'static str = "The Abschlussbuchungen of a Wirtschaftsjahr in their order, each with its kind (berechnet, gefragt, markiert), calculation, input needed, Buchungssatz and norm; computed on every read, never counted in a report or a Meldung until posted.";
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = Vorschlaege;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Vorschlaege, Error> {
        let j = jahr_laden(ctx, p.jahr, true).await?;
        let b = basis(ctx, &j).await?;
        let (vorschlaege, _) = vorschlaege(ctx, &j, &b).await?;
        let pruefungen = pruefungen(ctx, &j, &b).await?;
        Ok(Vorschlaege {
            jahr: p.jahr,
            vorschlaege,
            pruefungen,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UebernehmenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// One entry, or none for every computed one in order ("Alle übernehmen").
    #[serde(default)]
    pub schluessel: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AbschlussUebernommen")]
pub struct Uebernommen {
    #[serde(rename = "posted")]
    pub gebucht: Vec<(String, Uuid)>,
}

/// The close of a year with an open check (ja-wechsel-019): refused naming every open check with
/// its difference, unless the person confirms with a reason.
fn offen_fehler(offen: &[&Pruefung], jahr: i32, v: pruefen::Verweigert) -> Error {
    let liste = offen.iter().map(|p| p.text.clone()).collect::<Vec<_>>().join(" ");
    match v {
        pruefen::Verweigert::Offen => err(
            Code::Conflict,
            format!("checks of the year {jahr} are open: {liste}"),
            format!("Prüfungen des Jahres {jahr} sind offen: {liste}"),
        )
        .next("Clarify them where they are named, or close the year anyway: confirm it (bestaetigt true) and give the reason (grund).")
        .next_de("Kläre sie an der genannten Stelle, oder schließe das Jahr trotzdem ab: Bestätige es ausdrücklich und nenne den Grund."),
        pruefen::Verweigert::OhneGrund => err(
            Code::Validation,
            "closing a year with an open check needs the reason (grund)",
            "Wer ein Jahr mit offener Prüfung abschließt, nennt den Grund.",
        )
        .next("Give the reason why the year is closed with the open checks.")
        .next_de("Nenne den Grund, warum du das Jahr mit den offenen Prüfungen abschließt."),
    }
}

async fn posten(ctx: &mut Ctx, j: &Jahr, x: &Vorschlag, ersetzt: Option<Uuid>) -> Result<Uuid, Error> {
    let betrag = summe(&x.zeilen);
    let beleg = journal::eigenbeleg_anlegen(
        ctx,
        &EigenbelegEingabe {
            begruendung: tx(
                ctx,
                format!("Abschlussbuchung {}: calculation sheet", j.jahr),
                format!("Abschlussbuchung {}: Berechnungsblatt", j.jahr),
            ),
            empfaenger: "-".into(),
            zweck: format!("{}: {}", x.titel, x.rechnung.join("; ")),
        },
        j.stichtag,
        betrag,
        None,
    )
    .await?;
    let zeilen = x
        .zeilen
        .iter()
        .map(|l| Zeile {
            konto: l.konto.clone(),
            seite: if l.seite == "soll" { Seite::Soll } else { Seite::Haben },
            betrag: l.betrag,
            steuerschluessel: None,
            steuerschluessel_ab: None,
            rolle: None,
            meldedatum: None,
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        })
        .collect();
    let (id, _) = journal::buchen(
        ctx,
        &j.plan,
        Neu {
            betrieb: j.betrieb,
            datum: j.stichtag,
            text: x.titel.clone(),
            zeilen,
            belege: vec![beleg],
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: Some(json!({ "abschlussbuchung": x.schluessel, "jahr": j.jahr })),
        },
    )
    .await?;
    sqlx::query(
        "insert into abschlussbuchung (mandant_id, id, betrieb_id, jahr, schluessel, buchung_id, zeilen, ersetzt, erstellt_am)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(j.betrieb)
    .bind(j.jahr)
    .bind(&x.schluessel)
    .bind(id)
    .bind(serde_json::to_value(&x.zeilen).map_err(internal)?)
    .bind(ersetzt)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(id)
}

const STEUERN: [&str; 3] = ["gewerbesteuer", "koerperschaftsteuer", "solidaritaetszuschlag"];
/// The closing entries of the UG reserve: they follow the taxes, so they never hold them back.
const UG: [&str; 2] = ["ug_gewinnvortrag", "ug_ruecklage"];

pub struct AbschlussbuchungUebernehmen;

impl Command for AbschlussbuchungUebernehmen {
    const NAME: &'static str = "abschlussbuchung.adopt";
    const DESCRIPTION: &'static str = "Post one Abschlussbuchung (or every computed one in order) as a Buchung with its calculation sheet as Eigenbeleg; the Steuerrückstellungen only after every other entry is posted or declined. An open check blocks nothing here.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = UebernehmenPayload;
    type Output = Uebernommen;
    async fn handle(p: UebernehmenPayload, ctx: &mut Ctx) -> Result<Uebernommen, Error> {
        let j = jahr_laden(ctx, p.jahr, true).await?;
        let mut gebucht = vec![];
        loop {
            let b = basis(ctx, &j).await?;
            let (v, _) = vorschlaege(ctx, &j, &b).await?;
            let naechste = match &p.schluessel {
                Some(s) => v.iter().find(|x| &x.schluessel == s && x.zustand != "gebucht"),
                None => v
                    .iter()
                    .find(|x| x.art == Art::Berechnet && x.zustand == "vorgeschlagen" && !x.zeilen.is_empty()),
            };
            let Some(x) = naechste.cloned() else {
                if p.schluessel.is_some() && gebucht.is_empty() {
                    return Err(err(
                        Code::Conflict,
                        "this entry is posted or does not exist",
                        "Diese Abschlussbuchung ist gebucht oder gibt es nicht.",
                    ));
                }
                break;
            };
            if UG.contains(&x.schluessel.as_str()) && x.zeilen.is_empty() {
                return Err(err(
                    Code::Conflict,
                    "the reserve follows the other closing entries: post or decline them first, the Steuerrückstellungen included",
                    "Die Rücklage kommt nach den übrigen Abschlussbuchungen: Buche oder verwirf sie zuerst, auch die Steuerrückstellungen.",
                )
                .next("Post the other entries (abschlussbuchung.adopt), then this one.")
                .next_de("Erst die anderen Abschlussbuchungen buchen, dann diese"));
            }
            if x.zeilen.is_empty() || x.zustand == "frage" {
                return Err(err(
                    Code::Validation,
                    format!(
                        "this entry needs your input first: {}",
                        x.eingabe.clone().unwrap_or_default()
                    ),
                    format!(
                        "Diese Abschlussbuchung braucht zuerst deine Angabe: {}",
                        x.eingabe.clone().unwrap_or_default()
                    ),
                )
                .next("Give it with closing.set_input.")
                .next_de("Angabe in der Arbeitsmappe machen"));
            }
            if x.zustand == "ueberholt" {
                return Err(err(
                    Code::Conflict,
                    "this entry is posted with another amount; adjust it",
                    "Diese Abschlussbuchung ist mit einem anderen Betrag gebucht; passe sie an.",
                )
                .next("abschlussbuchung.adjust posts Storno and replacement.")
                .next_de("Abschlussbuchung anpassen"));
            }
            if STEUERN.contains(&x.schluessel.as_str())
                && v.iter().any(|y| {
                    !STEUERN.contains(&y.schluessel.as_str())
                        && !UG.contains(&y.schluessel.as_str())
                        && y.art != Art::Markiert
                        && !matches!(y.zustand.as_str(), "gebucht" | "abgelehnt")
                })
            {
                return Err(err(
                    Code::Conflict,
                    "the Steuerrückstellungen come last: post or decline every other entry first",
                    "Die Steuerrückstellungen kommen zuletzt: Buche oder verwirf zuerst alle anderen Abschlussbuchungen.",
                )
                .next("Post the other entries (abschlussbuchung.adopt) or decline them (closing.set_input verzicht_<schluessel>).")
                .next_de("Andere Abschlussbuchungen zuerst buchen oder verwerfen"));
            }
            let id = posten(ctx, &j, &x, None).await?;
            gebucht.push((x.schluessel.clone(), id));
            if p.schluessel.is_some() {
                break;
            }
        }
        Ok(Uebernommen { gebucht })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnpassenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub schluessel: String,
}

pub struct AbschlussbuchungAnpassen;

impl Command for AbschlussbuchungAnpassen {
    const NAME: &'static str = "abschlussbuchung.adjust";
    const DESCRIPTION: &'static str = "A posted Abschlussbuchung whose recomputed value differs: Storno and replacement in one transaction. Nothing is adjusted silently.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = AnpassenPayload;
    type Output = Uebernommen;
    async fn handle(p: AnpassenPayload, ctx: &mut Ctx) -> Result<Uebernommen, Error> {
        let j = jahr_laden(ctx, p.jahr, true).await?;
        let b = basis(ctx, &j).await?;
        let (v, _) = vorschlaege(ctx, &j, &b).await?;
        let Some(x) = v
            .iter()
            .find(|x| x.schluessel == p.schluessel && x.zustand == "ueberholt")
            .cloned()
        else {
            return Err(err(
                Code::Conflict,
                "this entry is not out of date",
                "Diese Abschlussbuchung ist nicht überholt.",
            ));
        };
        let alt = gebuchte(ctx, &j)
            .await?
            .remove(&p.schluessel)
            .ok_or_else(|| internal("posted entry"))?;
        journal::stornieren_zum(ctx, alt.buchung, j.stichtag).await?;
        let id = if x.zeilen.is_empty() {
            alt.buchung
        } else {
            posten(ctx, &j, &x, Some(alt.id)).await?
        };
        if x.zeilen.is_empty() {
            sqlx::query(
                "insert into abschlussbuchung (mandant_id, id, betrieb_id, jahr, schluessel, buchung_id, zeilen, ersetzt, erstellt_am)
                 values ($1, $2, $3, $4, $5, $6, '[]', $7, $8)",
            )
            .bind(ctx.target.id())
            .bind(Uuid::new_v4())
            .bind(j.betrieb)
            .bind(j.jahr)
            .bind(&p.schluessel)
            .bind(alt.buchung)
            .bind(alt.id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
        if STEUERN.contains(&p.schluessel.as_str()) {
            ctx.warn(
                "provision_differs",
                "The posted Steuerrückstellung differed from its recomputed value; it is replaced.",
                "Die gebuchte Steuerrückstellung wich vom neu gerechneten Wert ab; sie ist ersetzt.",
            );
        }
        Ok(Uebernommen {
            gebucht: vec![(p.schluessel, id)],
        })
    }
}

// ---------- Jahresabschluss ----------

#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Groessenklasse {
    pub klasse: Option<Klasse>,
    pub merkmale: Merkmale,
    #[serde(rename = "prior_year")]
    pub vorjahr: Option<Merkmale>,
    pub ueberschritten: Option<Klasse>,
    /// Rückfragen that decide the class (employees, the previous year, a holding).
    #[serde(rename = "questions")]
    pub fragen: Vec<String>,
}

async fn groessenklasse(ctx: &mut Ctx, j: &Jahr, aktiva: Betrag, umsatz: Betrag) -> Result<Groessenklasse, Error> {
    let mut fragen = vec![];
    let an = angabe(ctx, j, "arbeitnehmer")
        .await?
        .and_then(|w| w["anzahl"].as_str().and_then(|t| t.parse::<Betrag>().ok()));
    if an.is_none() {
        fragen.push(tx(ctx, "How many employees on average in the year (a quarter of those on 31.3., 30.6., 30.9. and 31.12., without apprentices)?", "Wie viele Arbeitnehmer im Jahresdurchschnitt (ein Viertel der am 31.3., 30.6., 30.9. und 31.12. Beschäftigten, ohne Auszubildende)?"));
    }
    let m = Merkmale {
        bilanzsumme: aktiva,
        umsatzerloese: umsatz,
        arbeitnehmer: an.unwrap_or_default(),
    };
    let frueher: Option<(Value, Value)> = sqlx::query_as(
        "select werte->'groessenklasse'->'merkmale', werte->'groessenklasse'->'klasse' from jahresabschluss where betrieb_id = $1 and jahr = $2 order by version desc limit 1",
    )
    .bind(j.betrieb)
    .bind(j.jahr - 1)
    .fetch_optional(ctx.db())
    .await?;
    let vj = angabe(ctx, j, "vorjahr").await?;
    let neugruendung = vj.as_ref().and_then(|v| v["neugruendung"].as_bool()) == Some(true);
    let (vorjahr, bisher): (Option<Merkmale>, Option<Klasse>) = match (&frueher, &vj) {
        (Some((mm, k)), _) => (
            serde_json::from_value(mm.clone()).ok(),
            serde_json::from_value(k.clone()).ok(),
        ),
        (None, Some(v)) if !neugruendung => (
            serde_json::from_value(v["merkmale"].clone()).ok(),
            serde_json::from_value(v["klasse"].clone()).ok(),
        ),
        _ => (None, None),
    };
    if vorjahr.is_none() && !neugruendung {
        fragen.push(tx(ctx, "The size class needs the marks of the previous Stichtag and the class of the previous year, or the answer that the company was founded in this year.", "Für die Größenklasse braucht Decuma die Merkmale des vorigen Stichtags und die Größenklasse des Vorjahres, oder die Angabe, dass die Gesellschaft in diesem Jahr gegründet wurde."));
    }
    let mut klasse = None;
    let mut ueberschritten = None;
    if an.is_some() && (vorjahr.is_some() || neugruendung) {
        match groesse::bestimmen(vorjahr.as_ref(), &m, bisher, &j.r.schwellen) {
            Ok(x) => {
                klasse = Some(x.klasse);
                ueberschritten = x.ueberschritten;
            }
            Err(_) => fragen.push(tx(
                ctx,
                "Which size class did the previous year have?",
                "Welche Größenklasse hatte das Vorjahr?",
            )),
        }
    }
    if klasse == Some(Klasse::Kleinst) {
        match angabe(ctx, j, "holding").await?.map(|w| (w["nur_beteiligungen"].as_bool(), w["klasse"].as_str().map(str::to_string))) {
            None | Some((None, _)) => fragen.push(tx(ctx, "Is the only purpose of the company to hold participations without managing them? Then it may not be a Kleinstkapitalgesellschaft (§ 267a Abs. 3 Nr. 3 HGB). That depends on your case; Decuma does not decide it. Answer the question (closing.set_input holding).", "Ist der einzige Zweck der Gesellschaft, Beteiligungen zu halten, ohne in deren Verwaltung einzugreifen? Dann ist sie womöglich keine Kleinstkapitalgesellschaft (§ 267a Abs. 3 Nr. 3 HGB). Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Beantworte die Frage zur Holding.")),
            Some((Some(true), Some(k))) if k == "klein" => klasse = Some(Klasse::Klein),
            Some((Some(true), Some(_))) | Some((Some(false), _)) => {}
            Some((Some(true), None)) => fragen.push(tx(ctx, "Whether the holding exclusion applies depends on your case; Decuma does not decide it. Give klasse klein or kleinst.", "Ob der Ausschluss für Holdings greift, hängt von deinem Fall ab. Decuma entscheidet das nicht. Gib die Größenklasse klein oder kleinst an.")),
        }
    }
    Ok(Groessenklasse {
        klasse: if fragen.is_empty() { klasse } else { None },
        merkmale: m,
        vorjahr,
        ueberschritten,
        fragen,
    })
}

#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Werte {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub stichtag: NaiveDate,
    pub form: String,
    #[serde(rename = "company_name")]
    pub firma: String,
    pub aktiva: Value,
    pub passiva: Value,
    pub guv: Value,
    pub bilanzsumme: Betrag,
    pub bilanzsumme_vorjahr: Betrag,
    pub jahresergebnis: Betrag,
    pub vermerke: Value,
    pub groessenklasse: Groessenklasse,
    pub anlagenspiegel: Vec<Spiegelzeile>,
    pub summenproben: Value,
    #[serde(rename = "preview")]
    pub vorschau: bool,
}

/// The canonical hash of the values: SHA-256 over the JSON Canonicalization Scheme (RFC 8785)
/// serialisation, hex; the same format as the Meldungsstand.
pub fn hash(werte: &Werte) -> Result<String, Error> {
    use sha2::Digest;
    let t = serde_jcs::to_string(werte).map_err(internal)?;
    Ok(hex::encode(sha2::Sha256::digest(t.as_bytes())))
}

fn summe_knoten(k: &[Knoten], f: fn(&Knoten) -> Betrag) -> Betrag {
    k.iter().map(f).sum()
}

/// The checks of the year-end of `jahr` alone, as `closing.workbook` lists them, without the
/// Abschlussbuchungen, the size class and the statements: what `attention.list` reads of a
/// Wirtschaftsjahr that still runs (#226), with its Stichtag. An error where the workbook would
/// refuse.
pub async fn nur_pruefungen(ctx: &mut Ctx, jahr: i32) -> Result<(NaiveDate, Vec<Pruefung>), Error> {
    let j = jahr_laden(ctx, jahr, true).await?;
    let b = basis(ctx, &j).await?;
    let pr = pruefungen(ctx, &j, &b).await?;
    decuma_auswertung::ohne_position_pruefen(&b, &decuma_auswertung::bilanz(&b, Form::Kleinst).ohne)?;
    Ok((j.stichtag, pr))
}

/// The Jahresabschluss of the books as posted, or with the closing entries not yet posted (the
/// preview, never the basis of an Aufstellung).
pub async fn werte(
    ctx: &mut Ctx,
    j: &Jahr,
    vorschau: bool,
    form: Option<Form>,
) -> Result<(Werte, Vec<Vorschlag>, Vec<Pruefung>), Error> {
    let mut b = basis(ctx, j).await?;
    let (v, _) = vorschlaege(ctx, j, &b).await?;
    let pr = pruefungen(ctx, j, &b).await?;
    if vorschau {
        for x in v.iter().filter(|x| matches!(x.zustand.as_str(), "vorgeschlagen")) {
            for l in &x.zeilen {
                b.zeilen.push(decuma_auswertung::Zeile {
                    datum: j.stichtag,
                    konto: l.konto.clone(),
                    soll: if l.seite == "soll" { l.betrag } else { Betrag::ZERO },
                    haben: if l.seite == "haben" { l.betrag } else { Betrag::ZERO },
                    kostenstelle: None,
                    eb: false,
                    sv: false,
                    posten: None,
                });
            }
        }
    }
    let probe = decuma_auswertung::bilanz(&b, Form::Kleinst);
    decuma_auswertung::ohne_position_pruefen(&b, &probe.ohne)?;
    let aktiva_summe = summe_knoten(&probe.aktiva, |n| n.wert);
    let (guv_kurz, _, _, _) = decuma_auswertung::guv_baum(&b, Form::Klein);
    let umsatz = {
        let mut u = Betrag::ZERO;
        fn such(k: &[Knoten], u: &mut Betrag) {
            for n in k {
                if n.position == "guv.1" {
                    *u += n.wert;
                }
                such(&n.kinder, u);
            }
        }
        such(&guv_kurz, &mut u);
        if u.is_zero() {
            u = b
                .erfolg_werte(b.z)
                .iter()
                .filter(|(k, _)| b.position(k).is_some_and(|p| p == "guv.1"))
                .map(|(_, w)| *w)
                .sum();
        }
        u
    };
    let gk = groessenklasse(ctx, j, aktiva_summe, umsatz).await?;
    let form = form.unwrap_or(match gk.klasse {
        Some(Klasse::Kleinst) => Form::Kleinst,
        _ => Form::Klein,
    });
    let t = decuma_auswertung::bilanz(&b, form);
    let (guv, ergebnis, _, _) = decuma_auswertung::guv_baum(&b, form);
    let salden = b.salden_bis(j.stichtag);
    // Vermerke: liabilities by remaining term from the loan records, towards Gesellschafter.
    let dl: Vec<(String, Betrag, NaiveDate, bool)> =
        sqlx::query_as("select konto, betrag, ende, gesellschafter from darlehen where betrieb_id = $1")
            .bind(j.betrieb)
            .fetch_all(ctx.db())
            .await?;
    let verb: Betrag = t
        .passiva
        .iter()
        .filter(|n| n.position == "passiva.C")
        .map(|n| n.wert)
        .sum();
    let ueber: Betrag = dl
        .iter()
        .filter(|d| d.2 > j.stichtag + chrono::Duration::days(365))
        .map(|d| d.1)
        .sum();
    let ges_konten: Vec<String> = dl
        .iter()
        .filter(|d| d.3)
        .map(|d| d.0.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let gegenueber: Betrag = ges_konten
        .iter()
        .map(|k| -salden.get(k).copied().unwrap_or_default())
        .sum::<Betrag>()
        + j.plan
            .konto_der_rolle("gesellschafter")
            .ok()
            .filter(|k| !ges_konten.contains(k))
            .map(|k| -salden.get(&k).copied().unwrap_or_default())
            .unwrap_or_default();
    let haft = angabe(ctx, j, "haftungsverhaeltnisse").await?;
    let vorschuss = angabe(ctx, j, "vorschuesse_geschaeftsfuehrer").await?;
    let firma: String = sqlx::query_scalar("select anzeigename from mandant")
        .fetch_one(ctx.db())
        .await?;
    let mut sp = vec![];
    let alle = anlagen(ctx, j.betrieb).await?;
    let mut pos: BTreeMap<String, Vec<Anlage>> = BTreeMap::new();
    for t in alle.iter().flat_map(|a| a.anlage.teile()) {
        let p = j
            .plan
            .konten
            .get(&t.konto)
            .and_then(|k| k.position.clone())
            .unwrap_or_default();
        pos.entry(p).or_default().push(t);
    }
    let gwg = gwg_als_abgang(ctx, j.stichtag).await?;
    for (p, a) in &pos {
        sp.push(verzeichnis::spiegel(
            p,
            a,
            j.jahr,
            &j.r,
            j.wj_monat,
            j.grenzen.rundung,
            gwg,
        ));
    }
    let passiva_summe = summe_knoten(&t.passiva, |n| n.wert);
    let w = Werte {
        jahr: j.jahr,
        stichtag: j.stichtag,
        form: format!("{form:?}").to_lowercase(),
        firma,
        aktiva: serde_json::to_value(&t.aktiva).map_err(internal)?,
        passiva: serde_json::to_value(&t.passiva).map_err(internal)?,
        guv: serde_json::to_value(&guv).map_err(internal)?,
        bilanzsumme: summe_knoten(&t.aktiva, |n| n.wert),
        bilanzsumme_vorjahr: summe_knoten(&t.aktiva, |n| n.vergleich),
        jahresergebnis: ergebnis,
        vermerke: json!({
            "verbindlichkeiten_restlaufzeit_bis_ein_jahr": verb - ueber,
            "verbindlichkeiten_restlaufzeit_ueber_ein_jahr": ueber,
            "gegenueber_gesellschaftern": gegenueber,
            "haftungsverhaeltnisse": haft,
            "vorschuesse_geschaeftsfuehrer": vorschuss,
        }),
        groessenklasse: gk,
        anlagenspiegel: sp,
        summenproben: json!({
            "aktiva_gleich_passiva": aktiva_summe == passiva_summe || summe_knoten(&t.aktiva, |n| n.wert) == passiva_summe,
            "guv_gleich_eigenkapitalveraenderung": t.ergebnis == ergebnis,
        }),
        vorschau,
    };
    Ok((w, v, pr))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LesenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// With the closing entries not yet posted (labelled as such; never aufgestellt).
    #[serde(default)]
    #[serde(rename = "preview")]
    pub vorschau: bool,
    /// The fuller form (klein) for a Kleinstkapitalgesellschaft.
    #[serde(default)]
    pub form: Option<Form>,
    #[serde(default)]
    pub format: Format,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Gespeichert {
    pub jahresabschluss_id: Uuid,
    pub version: i32,
    pub hash: String,
    #[serde(rename = "last_number")]
    pub letzte_nummer: i64,
    pub aufgestellt_am: chrono::DateTime<chrono::Utc>,
    /// A later Buchung dated in the year made it out of date.
    #[serde(rename = "superseded")]
    pub ueberholt: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct JahresabschlussAusgabe {
    pub werte: Werte,
    #[serde(rename = "saved")]
    pub gespeichert: Option<Gespeichert>,
    pub csv: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "file")]
    pub datei: Option<decuma_commands::export::Datei>,
}

async fn gespeichert(ctx: &mut Ctx, j: &Jahr) -> Result<Option<(Gespeichert, Value)>, Error> {
    let r: Option<(Uuid, i32, String, i64, chrono::DateTime<chrono::Utc>, Value)> = sqlx::query_as(
        "select id, version, hash, letzte_nummer, aufgestellt_am, werte from jahresabschluss where betrieb_id = $1 and jahr = $2 order by version desc limit 1",
    )
    .bind(j.betrieb)
    .bind(j.jahr)
    .fetch_optional(ctx.db())
    .await?;
    let Some((id, version, hash, nr, am, werte)) = r else {
        return Ok(None);
    };
    let spaeter: bool = sqlx::query_scalar(
        "select exists(select 1 from buchung where betrieb_id = $1 and nummer > $2 and datum between $3 and $4)",
    )
    .bind(j.betrieb)
    .bind(nr)
    .bind(j.beginn)
    .bind(j.stichtag)
    .fetch_one(ctx.db())
    .await?;
    Ok(Some((
        Gespeichert {
            jahresabschluss_id: id,
            version,
            hash,
            letzte_nummer: nr,
            aufgestellt_am: am,
            ueberholt: spaeter,
        },
        werte,
    )))
}

fn zeilen_csv(k: &Value, seite: &str, out: &mut Vec<Vec<String>>) {
    for n in k.as_array().into_iter().flatten() {
        out.push(vec![
            seite.into(),
            n["position"].as_str().unwrap_or_default().into(),
            n["bezeichnung"].as_str().unwrap_or_default().into(),
            n["wert"].as_str().unwrap_or_default().into(),
            n["vergleich"].as_str().unwrap_or_default().into(),
        ]);
        zeilen_csv(&n["kinder"], seite, out);
    }
}

pub struct JahresabschlussLesen;

impl Command for JahresabschlussLesen {
    const NAME: &'static str = "jahresabschluss.get";
    const DESCRIPTION: &'static str = "Bilanz, GuV, Vermerke and Anlagenspiegel of a Wirtschaftsjahr in the form of its size class, computed from the Journal (or the preview with the open closing entries), and the stored state if aufgestellt; as PDF with format pdf.";
    const KIND: Kind = Kind::Query;
    type Payload = LesenPayload;
    type Output = JahresabschlussAusgabe;
    async fn handle(p: LesenPayload, ctx: &mut Ctx) -> Result<JahresabschlussAusgabe, Error> {
        let j = jahr_laden(ctx, p.jahr, true).await?;
        let g = gespeichert(ctx, &j).await?;
        let werte = match (&g, p.vorschau) {
            (Some((_, w)), false) if p.form.is_none() => serde_json::from_value(w.clone()).map_err(internal)?,
            _ => werte(ctx, &j, p.vorschau, p.form).await?.0,
        };
        let csv = (p.format != Format::Json).then(|| {
            let mut rows = vec![];
            zeilen_csv(&werte.aktiva, "Aktiva", &mut rows);
            zeilen_csv(&werte.passiva, "Passiva", &mut rows);
            zeilen_csv(&werte.guv, "GuV", &mut rows);
            if let Some((s, _)) = &g {
                rows.push(vec![
                    "Hash".into(),
                    String::new(),
                    s.hash.clone(),
                    String::new(),
                    String::new(),
                ]);
            }
            decuma_commands::liste::csv_text(&["Seite", "Posten", "Bezeichnung", "Betrag", "Vorjahr"], &rows)
        });
        Ok(JahresabschlussAusgabe {
            werte,
            gespeichert: g.map(|x| x.0),
            csv,
            datei: None,
        })
    }
}

pub struct JahresabschlussAufstellen;

impl Command for JahresabschlussAufstellen {
    const NAME: &'static str = "jahresabschluss.prepare";
    const DESCRIPTION: &'static str = "Store the Jahresabschluss of a Wirtschaftsjahr as a state: values, hash, state of the books, rule data versions. Refused while a closing entry is neither posted nor declined, and above the small size class; an open check blocks nothing here.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = JahrPayload;
    type Output = Gespeichert;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Gespeichert, Error> {
        let j = jahr_laden(ctx, p.jahr, true).await?;
        if sperre::lage(ctx, j.betrieb, j.jahr).await? == Lage::Gesperrt {
            return Err(sperre::gesperrt(j.jahr));
        }
        let (w, v, _) = werte(ctx, &j, false, None).await?;
        let auf: Vec<String> = v
            .iter()
            .filter(|x| x.art != Art::Markiert && !matches!(x.zustand.as_str(), "gebucht" | "abgelehnt"))
            .map(|x| x.titel.clone())
            .collect();
        if !auf.is_empty() {
            return Err(err(
                Code::Conflict,
                format!("closing entries are neither posted nor declined: {}", auf.join(", ")),
                format!(
                    "Abschlussbuchungen sind weder gebucht noch verworfen: {}",
                    auf.join(", ")
                ),
            )
            .next(format!(
                "Post or decline them: #/steuern/jahresabschluss/{}/buchungen",
                j.jahr
            ))
            .next_de(format!(
                "Buchen oder verwerfen: #/steuern/jahresabschluss/{}/buchungen",
                j.jahr
            )));
        }
        match w.groessenklasse.klasse {
            None => {
                return Err(err(
                    Code::Conflict,
                    format!("the size class is open: {}", w.groessenklasse.fragen.join(" ")),
                    format!("Die Größenklasse ist offen: {}", w.groessenklasse.fragen.join(" ")),
                )
                .next(format!(
                    "Answer in the workbook: #/steuern/jahresabschluss/{}/vorbereiten",
                    j.jahr
                ))
                .next_de(format!(
                    "In der Arbeitsmappe beantworten: #/steuern/jahresabschluss/{}/vorbereiten",
                    j.jahr
                )));
            }
            Some(k) if k > Klasse::Klein => {
                return Err(err(
                    Code::Conflict,
                    "a company above the small size class needs an Anhang, a Lagebericht and possibly an audit, which Decuma does not produce",
                    "Eine Gesellschaft über der kleinen Größenklasse braucht Anhang, Lagebericht und gegebenenfalls eine Prüfung; das erstellt Decuma nicht.",
                )
                .next("Prepare the Jahresabschluss outside Decuma; the Bilanz and GuV of the Auswertungen help.")
                .next_de("Erstelle den Jahresabschluss außerhalb von Decuma; Bilanz und GuV der Auswertungen helfen."));
            }
            _ => {}
        }
        if let Some(d) = w
            .vermerke
            .get("gegenueber_gesellschaftern")
            .and_then(|x| x.as_str())
            .and_then(|x| x.parse::<Betrag>().ok())
            && d < Betrag::ZERO
        {
            ctx.warn("soll_saldo_gesellschafter", "A Gesellschafter owes the company: shown as a receivable. Whether it is a hidden distribution depends on your case; Decuma does not decide it. Record a loan with its terms, or leave it as it is.", "Ein Gesellschafter schuldet der Gesellschaft: als Forderung gezeigt. Ob es eine verdeckte Gewinnausschüttung ist, hängt von deinem Fall ab. Decuma entscheidet das nicht. Erfasse ein Darlehen mit seinen Bedingungen oder lass es, wie es ist.");
        }
        let h = hash(&w)?;
        let nr: i64 = sqlx::query_scalar("select coalesce(max(nummer), 0) from buchung where betrieb_id = $1")
            .bind(j.betrieb)
            .fetch_one(ctx.db())
            .await?;
        let version: i32 = sqlx::query_scalar(
            "select coalesce(max(version), 0) + 1 from jahresabschluss where betrieb_id = $1 and jahr = $2",
        )
        .bind(j.betrieb)
        .bind(j.jahr)
        .fetch_one(ctx.db())
        .await?;
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into jahresabschluss (mandant_id, id, betrieb_id, jahr, version, werte, hash, letzte_nummer, regelwerk, actor, aufgestellt_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(j.betrieb)
        .bind(j.jahr)
        .bind(version)
        .bind(serde_json::to_value(&w).map_err(internal)?)
        .bind(&h)
        .bind(nr)
        .bind(serde_json::to_value(&j.r.versionen).map_err(internal)?)
        .bind(actor(ctx))
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        frist_warnen(ctx, &j, w.groessenklasse.klasse, "aufstellung").await;
        Ok(Gespeichert {
            jahresabschluss_id: id,
            version,
            hash: h,
            letzte_nummer: nr,
            aufgestellt_am: ctx.now,
            ueberholt: false,
        })
    }
}

async fn frist_warnen(ctx: &mut Ctx, j: &Jahr, klasse: Option<Klasse>, schritt: &str) {
    let Some(t) = fristen::termine(&j.r, j.stichtag, klasse.unwrap_or(Klasse::Klein), false) else {
        return;
    };
    let frist = match schritt {
        "aufstellung" => t.aufstellung_spaetestens.unwrap_or(t.aufstellung),
        "feststellung" => t.feststellung,
        _ => t.offenlegung,
    };
    if ctx.heute() > frist {
        ctx.warn(
            "frist_expired",
            &format!("Recorded after its date {frist}."),
            &format!("Erfasst nach der Frist vom {}.", frist.format("%d.%m.%Y")),
        );
    }
}

async fn letzter(ctx: &mut Ctx, j: &Jahr) -> Result<(Gespeichert, Werte), Error> {
    let (g, w) = gespeichert(ctx, j).await?.ok_or_else(|| {
        err(
            Code::Conflict,
            format!("the Jahresabschluss {} is not aufgestellt", j.jahr),
            format!("Der Jahresabschluss {} ist nicht aufgestellt.", j.jahr),
        )
        .next(format!("Prepare it first: #/steuern/jahresabschluss/{}/bilanz", j.jahr))
        .next_de(format!(
            "Zuerst aufstellen: #/steuern/jahresabschluss/{}/bilanz",
            j.jahr
        ))
    })?;
    Ok((g, serde_json::from_value(w).map_err(internal)?))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeststellungPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// The hash of the stored Jahresabschluss the resolution refers to.
    pub hash: String,
    pub beschluss_am: NaiveDate,
    #[serde(default)]
    pub ausschuettung: Betrag,
    #[serde(default)]
    pub einstellung_gewinnruecklagen: Betrag,
    /// With an Einstellung: the Konto of the Gewinnrücklage (Passiva A.III) it goes to; the
    /// person chooses it (the Kontenrahmen offers a range).
    #[serde(default)]
    pub ruecklagenkonto: Option<String>,
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Festgestellt {
    pub id: Uuid,
    #[serde(flatten)]
    pub verwendung: buchungen::Verwendung,
    /// The Buchung of the Einstellung in Gewinnrücklagen on the day of the resolution.
    pub ruecklage_buchung: Option<Uuid>,
}

pub struct FeststellungVermerken;

impl Command for FeststellungVermerken {
    const NAME: &'static str = "jahresabschluss.record_feststellung";
    const DESCRIPTION: &'static str = "Record the Gesellschafter's Feststellung of the stored Jahresabschluss (by hash) and the Ergebnisverwendung: distribution and transfer to reserves out of what may be used, the rest carried forward.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = FeststellungPayload;
    type Output = Festgestellt;
    async fn handle(p: FeststellungPayload, ctx: &mut Ctx) -> Result<Festgestellt, Error> {
        let j = jahr_laden(ctx, p.jahr, true).await?;
        let (g, w) = letzter(ctx, &j).await?;
        if g.hash != p.hash || g.ueberholt {
            return Err(err(
                Code::Conflict,
                "the resolution must refer to the current stored Jahresabschluss",
                "Der Beschluss muss sich auf den aktuellen aufgestellten Jahresabschluss beziehen.",
            )
            .next("Prepare it again if it is out of date, and give its hash.")
            .next_de("Bei Bedarf neu aufstellen und dessen Hash angeben"));
        }
        let vortrag_vorjahre: Betrag = {
            let b = basis(ctx, &j).await?;
            let k = j.k(&j.r.konten.ergebnisvortrag_gewinn).ok();
            let v = j.k(&j.r.konten.ergebnisvortrag_verlust).ok();
            let s = b.salden_bis(j.stichtag);
            -(k.and_then(|k| s.get(&k).copied()).unwrap_or_default()
                + v.and_then(|k| s.get(&k).copied()).unwrap_or_default())
        };
        let x = buchungen::verwendung(
            w.jahresergebnis,
            vortrag_vorjahre,
            p.ausschuettung,
            p.einstellung_gewinnruecklagen,
        )
        .map_err(|v| {
            err(
                Code::Validation,
                format!("distribution and reserves exceed what may be used ({v})"),
                format!(
                    "Ausschüttung und Rücklagen übersteigen, was verwendet werden kann ({} Euro).",
                    euro(v)
                ),
            )
        })?;
        // The Einstellung is booked on the day of the resolution: Gewinnvortrag vor Verwendung an
        // the Gewinnrücklage (kb jahreswechsel-eroeffnung-und-festschreibung.md, "Nach dem
        // Beschluss"); the Vortrag needs no Buchung; the Ausschüttung with its withheld taxes is
        // booked in the administration of the company.
        let ruecklage = if x.einstellung_gewinnruecklagen > Betrag::ZERO {
            let plan = journal::plan(ctx, j.betrieb, p.beschluss_am, true).await?;
            let Some(k) = p.ruecklagenkonto.as_deref().filter(|k| {
                plan.konten
                    .get(*k)
                    .and_then(|x| x.position.as_deref())
                    .is_some_and(|x| x.starts_with("passiva.A.III"))
            }) else {
                return Err(err(
                    Code::Validation,
                    "an Einstellung in Gewinnrücklagen needs the Konto of the reserve (ruecklagenkonto, Passiva A.III)",
                    "Für die Einstellung in Gewinnrücklagen fehlt das Konto der Rücklage.",
                )
                .next("Which reserve depends on your case; Decuma does not decide it. Give the Konto of the Gewinnrücklage (Passiva A.III) as ruecklagenkonto.")
                .next_de("Welche Rücklage, hängt von deinem Fall ab. Decuma entscheidet das nicht. Wähle das Konto der Gewinnrücklage."));
            };
            let beleg = match p.beleg_id {
                Some(b) => b,
                None => {
                    journal::eigenbeleg_anlegen(
                        ctx,
                        &EigenbelegEingabe {
                            begruendung: tx(
                                ctx,
                                "Resolution of the Gesellschafter on the Ergebnisverwendung",
                                "Beschluss der Gesellschafter über die Ergebnisverwendung",
                            ),
                            empfaenger: "-".into(),
                            zweck: tx(
                                ctx,
                                format!("Einstellung in Gewinnrücklagen from {}", j.jahr),
                                format!("Einstellung in Gewinnrücklagen aus {}", j.jahr),
                            ),
                        },
                        p.beschluss_am,
                        x.einstellung_gewinnruecklagen,
                        None,
                    )
                    .await?
                }
            };
            let z = |konto: String, seite: Seite| Zeile {
                konto,
                seite,
                betrag: x.einstellung_gewinnruecklagen,
                steuerschluessel: None,
                steuerschluessel_ab: None,
                rolle: None,
                meldedatum: None,
                bei_zahlung: false,
                leistung_meldedatum: None,
                kostenstelle_id: None,
            };
            let (id, _) = journal::buchen(
                ctx,
                &plan,
                Neu {
                    betrieb: j.betrieb,
                    datum: p.beschluss_am,
                    text: tx(
                        ctx,
                        format!("Einstellung in Gewinnrücklagen from {}", j.jahr),
                        format!("Einstellung in Gewinnrücklagen aus {}", j.jahr),
                    ),
                    zeilen: vec![
                        z(plan.konto_der_regel(&j.r.konten.ergebnisvortrag_gewinn)?, Seite::Soll),
                        z(k.to_string(), Seite::Haben),
                    ],
                    belege: vec![beleg],
                    vorgang: None,
                    storno_von: None,
                    korrektur_von: None,
                    erfassung: Some(json!({ "ergebnisverwendung": j.jahr })),
                },
            )
            .await?;
            Some(id)
        } else {
            None
        };
        if x.ausschuettung > Betrag::ZERO {
            ctx.warn("distribution_check", "A distribution: whether capital maintenance (§ 30 GmbHG) allows it depends on your case; Decuma does not decide it. The distribution and its withholding tax are booked in the administration of the company.", "Eine Ausschüttung: Ob die Kapitalerhaltung (§ 30 GmbHG) sie zulässt, hängt von deinem Fall ab. Decuma entscheidet das nicht. Gebucht werden sie und die Kapitalertragsteuer in der Verwaltung der Gesellschaft.");
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into feststellung (mandant_id, id, jahresabschluss_id, beschluss_am, ausschuettung, einstellung_gewinnruecklagen, vortrag, beleg_id, actor, erfasst_am)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(g.jahresabschluss_id)
        .bind(p.beschluss_am)
        .bind(x.ausschuettung)
        .bind(x.einstellung_gewinnruecklagen)
        .bind(x.vortrag)
        .bind(p.beleg_id)
        .bind(actor(ctx))
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        frist_warnen(ctx, &j, w.groessenklasse.klasse, "feststellung").await;
        Ok(Festgestellt {
            id,
            verwendung: x,
            ruecklage_buchung: ruecklage,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OffenlegungPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// hinterlegung (Kleinstkapitalgesellschaft only) or veroeffentlichung.
    pub weg: String,
    pub am: NaiveDate,
    /// The register's confirmation as a stored Beleg.
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
}

pub struct OffenlegungVermerken;

impl Command for OffenlegungVermerken {
    const NAME: &'static str = "jahresabschluss.record_disclosure";
    const DESCRIPTION: &'static str = "Record the Offenlegung of the festgestellt Jahresabschluss: way (Hinterlegung for a Kleinstkapitalgesellschaft, or Veröffentlichung), day and the register's confirmation.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = OffenlegungPayload;
    type Output = Erfasst;
    async fn handle(p: OffenlegungPayload, ctx: &mut Ctx) -> Result<Erfasst, Error> {
        let j = jahr_laden(ctx, p.jahr, true).await?;
        let (g, w) = letzter(ctx, &j).await?;
        let fest: bool = sqlx::query_scalar("select exists(select 1 from feststellung where jahresabschluss_id = $1)")
            .bind(g.jahresabschluss_id)
            .fetch_one(ctx.db())
            .await?;
        if !fest {
            return Err(err(
                Code::Conflict,
                "the Offenlegung follows the Feststellung; record that first",
                "Die Offenlegung folgt der Feststellung; vermerke zuerst die Feststellung.",
            )
            .next(format!("#/steuern/jahresabschluss/{}/feststellen", j.jahr))
            .next_de(format!(
                "Feststellung vermerken: #/steuern/jahresabschluss/{}/feststellen",
                j.jahr
            )));
        }
        match p.weg.as_str() {
            "veroeffentlichung" => {}
            "hinterlegung" if w.groessenklasse.klasse == Some(Klasse::Kleinst) => {}
            "hinterlegung" => {
                return Err(err(
                    Code::Validation,
                    "Hinterlegung is open to a Kleinstkapitalgesellschaft only (§ 326 Abs. 2 HGB)",
                    "Hinterlegen kann nur eine Kleinstkapitalgesellschaft (§ 326 Abs. 2 HGB).",
                ));
            }
            _ => {
                return Err(err(
                    Code::Validation,
                    "weg is hinterlegung or veroeffentlichung",
                    "Weg ist hinterlegung oder veroeffentlichung.",
                ));
            }
        }
        let id = Uuid::new_v4();
        sqlx::query("insert into offenlegung (mandant_id, id, jahresabschluss_id, weg, am, beleg_id, actor, erfasst_am) values ($1, $2, $3, $4, $5, $6, $7, $8)")
            .bind(ctx.target.id())
            .bind(id)
            .bind(g.jahresabschluss_id)
            .bind(&p.weg)
            .bind(p.am)
            .bind(p.beleg_id)
            .bind(actor(ctx))
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        frist_warnen(ctx, &j, w.groessenklasse.klasse, "offenlegung").await;
        Ok(Erfasst { id })
    }
}

// ---------- Saldenvortrag, lock, Berichtigung, Aufbewahrung ----------

#[derive(Serialize, schemars::JsonSchema)]
pub struct VortragAusgabe {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// The opening day of the next Wirtschaftsjahr.
    pub eroeffnung: NaiveDate,
    #[serde(flatten)]
    pub vortrag: vortrag::Saldenvortrag,
    /// Computed on every read while the year is not locked; posted with the lock.
    pub vorlaeufig: bool,
    pub buchung_id: Option<Uuid>,
}

async fn vortrag_rechnen(ctx: &mut Ctx, j: &Jahr) -> Result<vortrag::Saldenvortrag, Error> {
    let b = basis(ctx, j).await?;
    let mut salden = b.salden_bis(j.stichtag);
    // Lines of the Saldenvortrag of the next year are not part of the closing balances.
    salden.retain(|k, _| b.plan.konten.get(k).is_none_or(|k| k.art != "vortrag"));
    // The Konten of the Ergebnisverwendung of a UG are part of the result carried forward.
    let erfolg = |k: &str| b.erfolg(k) || b.verwendung(k);
    let (g, v) = (
        j.k(&j.r.konten.ergebnisvortrag_gewinn)?,
        j.k(&j.r.konten.ergebnisvortrag_verlust)?,
    );
    Ok(vortrag::ableiten(
        &salden,
        erfolg,
        |k| b.plan.konten.get(k).is_some_and(|k| k.art == "vortrag"),
        (&g, &v),
    ))
}

pub struct JahrSaldenvortrag;

impl Command for JahrSaldenvortrag {
    const NAME: &'static str = "year.balance_carryforward";
    const DESCRIPTION: &'static str = "The opening values of the next Wirtschaftsjahr derived from the closing balances of this one (never typed): every Bestandskonto with its balance, the result as Ergebnisvortrag; it changes until the year is locked.";
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = VortragAusgabe;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<VortragAusgabe, Error> {
        let j = jahr_laden(ctx, p.jahr, false).await?;
        let gesperrt = sperre::lage(ctx, j.betrieb, j.jahr).await? == Lage::Gesperrt;
        let buchung: Option<Uuid> = sqlx::query_scalar("select s.saldenvortrag_buchung from jahressperre s left join buchung b on b.id = s.saldenvortrag_buchung where s.betrieb_id = $1 and s.jahr = $2 order by s.gesperrt_am desc, b.nummer desc nulls last limit 1")
            .bind(j.betrieb)
            .bind(j.jahr)
            .fetch_optional(ctx.db())
            .await?
            .flatten();
        Ok(VortragAusgabe {
            jahr: j.jahr,
            eroeffnung: j.stichtag + chrono::Duration::days(1),
            vortrag: vortrag_rechnen(ctx, &j).await?,
            vorlaeufig: !gesperrt,
            buchung_id: buchung.filter(|_| gesperrt),
        })
    }
}

/// Posts the Saldenvortrag as one marked Buchung on the first day of the next year against the
/// Saldenvortrag Konto, citing the stored Jahresabschluss.
async fn vortrag_buchen(ctx: &mut Ctx, j: &Jahr, hash: &str) -> Result<Uuid, Error> {
    let v = vortrag_rechnen(ctx, j).await?;
    let tag = j.stichtag + chrono::Duration::days(1);
    let plan = journal::plan(ctx, j.betrieb, tag, true).await?;
    let gegen = plan.konto_der_regel(&j.r.konten.saldenvortrag)?;
    let mut zeilen = vec![];
    for z in &v.zeilen {
        let (seite, gseite) = if z.saldo > Betrag::ZERO {
            (Seite::Soll, Seite::Haben)
        } else {
            (Seite::Haben, Seite::Soll)
        };
        for (konto, s) in [(z.konto.clone(), seite), (gegen.clone(), gseite)] {
            zeilen.push(Zeile {
                konto,
                seite: s,
                betrag: z.saldo.abs(),
                steuerschluessel: None,
                steuerschluessel_ab: None,
                rolle: None,
                meldedatum: None,
                bei_zahlung: false,
                leistung_meldedatum: None,
                kostenstelle_id: None,
            });
        }
    }
    if zeilen.is_empty() {
        return Ok(Uuid::nil());
    }
    let beleg = journal::eigenbeleg_anlegen(
        ctx,
        &EigenbelegEingabe {
            begruendung: tx(
                ctx,
                format!("Saldenvortrag from the Jahresabschluss {} ({hash})", j.jahr),
                format!("Saldenvortrag aus dem Jahresabschluss {} ({hash})", j.jahr),
            ),
            empfaenger: "-".into(),
            zweck: tx(
                ctx,
                "Opening values of the Wirtschaftsjahr",
                "Eröffnungswerte des Wirtschaftsjahres",
            ),
        },
        tag,
        v.summe_soll,
        None,
    )
    .await?;
    let (id, _) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: j.betrieb,
            datum: tag,
            text: tx(
                ctx,
                format!("Saldenvortrag {}", j.jahr),
                format!("Saldenvortrag {}", j.jahr),
            ),
            zeilen,
            belege: vec![beleg],
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: Some(json!({ "saldenvortrag": j.jahr, "jahresabschluss": hash })),
        },
    )
    .await?;
    Ok(id)
}

fn nur_mensch(ctx: &Ctx, name: &str, jahr: i32) -> Result<(), Error> {
    if matches!(ctx.actor, Actor::Human { .. }) {
        return Ok(());
    }
    Err(err(
        Code::NeedsHuman,
        format!("{name} needs a person of the Mandant; an API-Schlüssel, a Regel or the Agent cannot do it"),
        "Das braucht einen Menschen; ein API-Schlüssel, eine Regel oder der Agent kann es nicht.",
    )
    .next(format!(
        "A person does it on the screen #/steuern/jahresabschluss/{jahr}/jahreswechsel"
    ))
    .next_de(format!(
        "Ein Mensch erledigt das im Bildschirm #/steuern/jahresabschluss/{jahr}/jahreswechsel"
    )))
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Gesperrt {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "last_number")]
    pub letzte_nummer: i64,
    pub jahresabschluss_hash: String,
    pub saldenvortrag_buchung: Option<Uuid>,
    pub meldungen: Vec<String>,
    /// After a Berichtigung: the Meldungen that rest on the year, each needing a Berichtigung.
    pub berichtigung_noetig: Vec<String>,
    /// The checks that were open when the person closed the year with confirmation; stored with
    /// the lock, as are the person, the time and the reason.
    pub offene_pruefungen: Vec<Pruefung>,
    #[serde(rename = "reason")]
    pub grund: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FestschreibenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// The person closes the year although a check is open (needs `grund`); without an open
    /// check nothing is asked.
    #[serde(default)]
    pub bestaetigt: bool,
    #[serde(default)]
    #[serde(rename = "reason")]
    pub grund: Option<String>,
}

async fn meldungen(ctx: &mut Ctx, j: &Jahr) -> Result<Vec<String>, Error> {
    Ok(
        sqlx::query_scalar("select distinct meldung from uebermittlung where von >= $1 and bis <= $2 order by 1")
            .bind(j.beginn)
            .bind(j.stichtag)
            .fetch_all(ctx.db())
            .await?,
    )
}

/// The lock of a year (also the close of a Berichtigung): preconditions, the stored state, the
/// Saldenvortrag posted (replacing an earlier one by Storno).
async fn sperren(
    ctx: &mut Ctx,
    j: &Jahr,
    berichtigung: Option<Uuid>,
    p: &FestschreibenPayload,
) -> Result<Gesperrt, Error> {
    let (g, _) = letzter(ctx, j).await?;
    if g.ueberholt {
        return Err(err(
            Code::Conflict,
            "the stored Jahresabschluss is out of date: a later Buchung changed the year",
            "Der aufgestellte Jahresabschluss ist überholt: Eine spätere Buchung hat das Jahr verändert.",
        )
        .next(format!(
            "Prepare the Jahresabschluss again: #/steuern/jahresabschluss/{}/bilanz",
            j.jahr
        ))
        .next_de(format!(
            "Jahresabschluss neu aufstellen: #/steuern/jahresabschluss/{}/bilanz",
            j.jahr
        )));
    }
    let b = basis(ctx, j).await?;
    let (v, _) = vorschlaege(ctx, j, &b).await?;
    let pr = pruefungen(ctx, j, &b).await?;
    let offen: Vec<&Pruefung> = pr.iter().filter(|x| x.stand == "offen").collect();
    let bestaetigt = pruefen::abschliessen(offen.len(), p.bestaetigt, p.grund.as_deref())
        .map_err(|v| offen_fehler(&offen, j.jahr, v))?;
    if v.iter()
        .any(|x| x.art != Art::Markiert && !matches!(x.zustand.as_str(), "gebucht" | "abgelehnt"))
    {
        return Err(err(
            Code::Conflict,
            "a closing entry is neither posted nor declined",
            "Eine Abschlussbuchung ist weder gebucht noch verworfen.",
        ));
    }
    let vt = vortrag_rechnen(ctx, j).await?;
    if vt.summe_soll != vt.summe_haben {
        return Err(internal("the Saldenvortrag does not balance"));
    }
    // A Berichtigung replaces the posted Saldenvortrag by Storno and a new Buchung.
    let alt: Option<Uuid> = sqlx::query_scalar("select s.saldenvortrag_buchung from jahressperre s left join buchung b on b.id = s.saldenvortrag_buchung where s.betrieb_id = $1 and s.jahr = $2 order by s.gesperrt_am desc, b.nummer desc nulls last limit 1")
        .bind(j.betrieb)
        .bind(j.jahr)
        .fetch_optional(ctx.db())
        .await?
        .flatten();
    if let Some(a) = alt.filter(|a| !a.is_nil()) {
        journal::stornieren_zum(ctx, a, j.stichtag + chrono::Duration::days(1)).await?;
    }
    let neu = vortrag_buchen(ctx, j, &g.hash).await?;
    let ms = meldungen(ctx, j).await?;
    sqlx::query(
        "insert into jahressperre (mandant_id, id, betrieb_id, jahr, letzte_nummer, jahresabschluss_id, jahresabschluss_hash, meldungen,
           saldenvortrag_buchung, berichtigung_id, actor, gesperrt_am, offene_pruefungen, bestaetigt, grund)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(j.betrieb)
    .bind(j.jahr)
    .bind(g.letzte_nummer)
    .bind(g.jahresabschluss_id)
    .bind(&g.hash)
    .bind(json!(ms))
    .bind((!neu.is_nil()).then_some(neu))
    .bind(berichtigung)
    .bind(actor(ctx))
    .bind(ctx.now)
    .bind(json!(offen))
    .bind(bestaetigt)
    .bind(bestaetigt.then(|| p.grund.as_deref().unwrap_or_default().trim().to_string()))
    .execute(ctx.db())
    .await?;
    let fest: bool = sqlx::query_scalar("select exists(select 1 from feststellung where jahresabschluss_id = $1)")
        .bind(g.jahresabschluss_id)
        .fetch_one(ctx.db())
        .await?;
    if !fest {
        ctx.warn("feststellung_open", "The Feststellung by the Gesellschafter is not recorded yet; record it with its date when it is made (jahresabschluss.record_feststellung).", "Die Feststellung durch die Gesellschafter ist noch nicht vermerkt; vermerke sie mit ihrem Datum, wenn sie erfolgt ist.");
    }
    Ok(Gesperrt {
        jahr: j.jahr,
        letzte_nummer: g.letzte_nummer,
        jahresabschluss_hash: g.hash,
        saldenvortrag_buchung: (!neu.is_nil()).then_some(neu),
        berichtigung_noetig: if berichtigung.is_some() { ms.clone() } else { vec![] },
        meldungen: ms,
        offene_pruefungen: offen.into_iter().cloned().collect(),
        grund: bestaetigt.then(|| p.grund.clone().unwrap_or_default().trim().to_string()),
    })
}

pub struct JahrFestschreiben;

impl Command for JahrFestschreiben {
    const NAME: &'static str = "year.festschreiben";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Person;
    const DESCRIPTION: &'static str = "Lock a Wirtschaftsjahr with its stored Jahresabschluss (a person of the Mandant only): stores who, when and the state of the books, posts the Saldenvortrag; afterwards a Buchung dated in the year is refused. With an open check it is refused unless the person confirms (bestaetigt) with a reason (grund); the lock then stores the open checks, the confirmation and the reason.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = FestschreibenPayload;
    type Output = Gesperrt;
    async fn handle(p: FestschreibenPayload, ctx: &mut Ctx) -> Result<Gesperrt, Error> {
        nur_mensch(ctx, Self::NAME, p.jahr)?;
        let j = jahr_laden(ctx, p.jahr, true).await?;
        match sperre::lage(ctx, j.betrieb, j.jahr).await? {
            Lage::Gesperrt => {
                return Err(err(
                    Code::Conflict,
                    format!("the year {} is locked", j.jahr),
                    format!("Das Jahr {} ist festgeschrieben.", j.jahr),
                ));
            }
            Lage::Berichtigung(_) => {
                return Err(err(
                    Code::Conflict,
                    "the year is under Berichtigung: close it with year.complete_amendment",
                    "Das Jahr wird berichtigt: Schließe die Berichtigung ab.",
                ));
            }
            Lage::Offen => {}
        }
        sperren(ctx, &j, None, &p).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BerichtigungPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "reason")]
    pub grund: String,
}

pub struct JahrBerichtigungBeginnen;

impl Command for JahrBerichtigungBeginnen {
    const NAME: &'static str = "year.start_amendment";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Person;
    const DESCRIPTION: &'static str = "Open a locked Wirtschaftsjahr as a named Berichtigung with a reason (a person of the Mandant only); Buchungen dated in it are accepted again and carry the reference. Refused while a later year is locked.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = BerichtigungPayload;
    type Output = Erfasst;
    async fn handle(p: BerichtigungPayload, ctx: &mut Ctx) -> Result<Erfasst, Error> {
        nur_mensch(ctx, Self::NAME, p.jahr)?;
        if p.grund.trim().is_empty() {
            return Err(err(
                Code::Validation,
                "a Berichtigung needs its reason",
                "Eine Berichtigung braucht ihren Grund.",
            ));
        }
        let j = jahr_laden(ctx, p.jahr, true).await?;
        if sperre::lage(ctx, j.betrieb, j.jahr).await? != Lage::Gesperrt {
            return Err(err(
                Code::Conflict,
                format!("the year {} is not locked", j.jahr),
                format!("Das Jahr {} ist nicht festgeschrieben.", j.jahr),
            ));
        }
        if sperre::lage(ctx, j.betrieb, j.jahr + 1).await? == Lage::Gesperrt {
            return Err(err(
                Code::Conflict,
                format!("the year {} is locked too: a mistake found later is either corrected in the year of origin or caught up in the first open year. That depends on your case; Decuma does not decide it.", j.jahr + 1),
                format!("Das Jahr {} ist ebenfalls festgeschrieben: Ein später entdeckter Fehler wird entweder im Ursprungsjahr berichtigt oder im ersten offenen Jahr nachgeholt. Das hängt von deinem Fall ab. Decuma entscheidet das nicht.", j.jahr + 1),
            )
            .next(format!("Either begin the Berichtigung of {} first, or book the correction in the first open year.", j.jahr + 1))
            .next_de(format!("Entweder zuerst {} berichtigen oder die Korrektur im ersten offenen Jahr buchen", j.jahr + 1)));
        }
        let id = Uuid::new_v4();
        sqlx::query("insert into berichtigung (mandant_id, id, betrieb_id, jahr, grund, actor, begonnen_am) values ($1, $2, $3, $4, $5, $6, $7)")
            .bind(ctx.target.id())
            .bind(id)
            .bind(j.betrieb)
            .bind(j.jahr)
            .bind(p.grund.trim())
            .bind(actor(ctx))
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        let festgestellt: bool = sqlx::query_scalar("select exists(select 1 from feststellung f join jahresabschluss a on a.id = f.jahresabschluss_id where a.betrieb_id = $1 and a.jahr = $2)")
            .bind(j.betrieb)
            .bind(j.jahr)
            .fetch_one(ctx.db())
            .await?;
        if festgestellt {
            ctx.warn("feststellung_update", "The Jahresabschluss of this year is festgestellt: a changed one needs a new resolution of the Gesellschafter, and the change is offengelegt too (§ 325 Abs. 1b HGB). Record the new resolution and the Offenlegung when they are made.", "Der Jahresabschluss dieses Jahres ist festgestellt: Ein geänderter braucht einen neuen Beschluss der Gesellschafter, und auch die Änderung wird offengelegt (§ 325 Abs. 1b HGB). Vermerke den neuen Beschluss und die Offenlegung, wenn sie erfolgt sind.");
        }
        Ok(Erfasst { id })
    }
}

pub struct JahrBerichtigungAbschliessen;

impl Command for JahrBerichtigungAbschliessen {
    const NAME: &'static str = "year.complete_amendment";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Person;
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Close the Berichtigung of a year: the checks run again, a new Jahresabschluss is stored beside the earlier one (aufstellen first), the posted Saldenvortrag is replaced by Storno and new Buchung, and the Meldungen resting on the year are returned as needing a Berichtigung. An open check needs the confirmation with a reason, as for year.festschreiben.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = FestschreibenPayload;
    type Output = Gesperrt;
    async fn handle(p: FestschreibenPayload, ctx: &mut Ctx) -> Result<Gesperrt, Error> {
        nur_mensch(ctx, Self::NAME, p.jahr)?;
        let j = jahr_laden(ctx, p.jahr, true).await?;
        let Lage::Berichtigung(id) = sperre::lage(ctx, j.betrieb, j.jahr).await? else {
            return Err(err(
                Code::Conflict,
                "no Berichtigung of this year is open",
                "Für dieses Jahr ist keine Berichtigung offen.",
            ));
        };
        let mut g = sperren(ctx, &j, Some(id), &p).await?;
        if !g.berichtigung_noetig.is_empty() {
            ctx.warn("berichtigung_noetig", "The Meldungen of the year rest on changed books: an incorrect return must be corrected without delay (§ 153 Abs. 1 AO).", "Die Meldungen des Jahres beruhen auf geänderten Büchern: Eine unrichtige Erklärung ist unverzüglich zu berichtigen (§ 153 Abs. 1 AO).");
        }
        g.berichtigung_noetig.sort();
        Ok(g)
    }
}

// ---------- the workbook ----------

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AbschlussSchritt")]
pub struct Schritt {
    /// vorbereiten, buchungen, bilanz, feststellen, uebermitteln, jahreswechsel.
    #[serde(rename = "step")]
    pub schritt: String,
    /// erledigt, offen, blockiert.
    #[serde(rename = "state")]
    pub zustand: String,
    pub text: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Arbeitsmappe {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "start")]
    pub beginn: NaiveDate,
    pub stichtag: NaiveDate,
    #[serde(rename = "steps")]
    pub schritte: Vec<Schritt>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Option<String>,
    #[serde(rename = "checks")]
    pub pruefungen: Vec<Pruefung>,
    #[serde(rename = "proposals")]
    pub vorschlaege: Vec<Vorschlag>,
    pub groessenklasse: Groessenklasse,
    pub termine: Option<fristen::Termine>,
    /// The dates of HGB and GmbHG are the unshifted calendar days.
    pub termine_ohne_verschiebung: bool,
    pub jahresabschluss: Option<Gespeichert>,
    pub feststellung: Option<NaiveDate>,
    pub offenlegung: Option<NaiveDate>,
    /// offen, gesperrt or berichtigung.
    pub sperre: String,
    /// When the person closed the year with open checks: the reason and the checks as stored with
    /// the lock.
    pub bestaetigung: Option<AbschlussBestaetigung>,
    pub aufbewahrung: Vec<fristen::Aufbewahrung>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AbschlussBestaetigung {
    #[serde(rename = "reason")]
    pub grund: String,
    #[serde(rename = "checks")]
    pub pruefungen: Vec<String>,
}

pub struct AbschlussArbeitsmappe;

impl Command for AbschlussArbeitsmappe {
    const NAME: &'static str = "closing.workbook";
    const DESCRIPTION: &'static str = "The workbook of the year-end of a Wirtschaftsjahr: steps with their state and the one next step, the checks, the Abschlussbuchungen, the size class with its marks, the dates, the stored Jahresabschluss, Feststellung, Offenlegung, the lock and the retention.";
    const KIND: Kind = Kind::Query;
    type Payload = JahrPayload;
    type Output = Arbeitsmappe;
    async fn handle(p: JahrPayload, ctx: &mut Ctx) -> Result<Arbeitsmappe, Error> {
        let j = jahr_laden(ctx, p.jahr, true).await?;
        let (w, v, pr) = werte(ctx, &j, true, None).await?;
        let g = gespeichert(ctx, &j).await?.map(|x| x.0);
        let fest: Option<NaiveDate> = sqlx::query_scalar("select f.beschluss_am from feststellung f join jahresabschluss a on a.id = f.jahresabschluss_id where a.betrieb_id = $1 and a.jahr = $2 order by f.erfasst_am desc limit 1")
            .bind(j.betrieb)
            .bind(j.jahr)
            .fetch_optional(ctx.db())
            .await?;
        let off: Option<NaiveDate> = sqlx::query_scalar("select o.am from offenlegung o join jahresabschluss a on a.id = o.jahresabschluss_id where a.betrieb_id = $1 and a.jahr = $2 order by o.erfasst_am desc limit 1")
            .bind(j.betrieb)
            .bind(j.jahr)
            .fetch_optional(ctx.db())
            .await?;
        let lage = sperre::lage(ctx, j.betrieb, j.jahr).await?;
        let bestaetigung: Option<(String, Value)> = sqlx::query_as(
            "select grund, offene_pruefungen from jahressperre where betrieb_id = $1 and jahr = $2 and bestaetigt order by gesperrt_am desc limit 1",
        )
        .bind(j.betrieb)
        .bind(j.jahr)
        .fetch_optional(ctx.db())
        .await?;
        let bestaetigung = bestaetigung
            .filter(|_| lage != Lage::Offen)
            .map(|(grund, p)| AbschlussBestaetigung {
                grund,
                pruefungen: p
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x["text"].as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
            });
        let offen = pr.iter().any(|x| x.stand == "offen") || !w.groessenklasse.fragen.is_empty();
        let buchungen_fertig = v
            .iter()
            .all(|x| x.art == Art::Markiert || matches!(x.zustand.as_str(), "gebucht" | "abgelehnt"));
        let aufgestellt = g.as_ref().is_some_and(|g| !g.ueberholt);
        let gesperrt = lage == Lage::Gesperrt;
        let s = |schritt: &str, fertig: bool, en: &str, de: &str, ctx: &Ctx| Schritt {
            schritt: schritt.into(),
            zustand: if fertig { "erledigt" } else { "offen" }.into(),
            text: tx(ctx, en, de),
        };
        let schritte = vec![
            s(
                "vorbereiten",
                !offen,
                "Checks of the books and the size class",
                "Prüfungen der Bücher und Größenklasse",
                ctx,
            ),
            s(
                "buchungen",
                buchungen_fertig,
                "Abschlussbuchungen posted or declined",
                "Abschlussbuchungen gebucht oder verworfen",
                ctx,
            ),
            s(
                "bilanz",
                aufgestellt,
                "Jahresabschluss aufgestellt",
                "Jahresabschluss aufgestellt",
                ctx,
            ),
            s(
                "feststellen",
                fest.is_some(),
                "Feststellung and Ergebnisverwendung recorded",
                "Feststellung und Ergebnisverwendung vermerkt",
                ctx,
            ),
            s(
                "uebermitteln",
                off.is_some(),
                "Offenlegung recorded",
                "Offenlegung vermerkt",
                ctx,
            ),
            s(
                "jahreswechsel",
                gesperrt,
                "Year locked, Saldenvortrag posted",
                "Jahr festgeschrieben, Saldenvortrag gebucht",
                ctx,
            ),
        ];
        let naechster = schritte
            .iter()
            .find(|x| x.zustand != "erledigt")
            .map(|x| x.schritt.clone());
        let mut aufb = vec![];
        let letzte: Option<NaiveDate> = sqlx::query_scalar(
            "select max(erstellt_am)::date from buchung where betrieb_id = $1 and datum between $2 and $3",
        )
        .bind(j.betrieb)
        .bind(j.beginn)
        .bind(j.stichtag)
        .fetch_one(ctx.db())
        .await?;
        if let Some(t) = letzte.or(Some(j.stichtag)) {
            aufb.extend(fristen::aufbewahrung(&j.r, "buecher", t, None));
            aufb.extend(fristen::aufbewahrung(&j.r, "belege", j.stichtag, None));
        }
        if let Some(gg) = &g {
            aufb.extend(fristen::aufbewahrung(
                &j.r,
                "jahresabschluss",
                gg.aufgestellt_am.date_naive(),
                fest,
            ));
        }
        Ok(Arbeitsmappe {
            jahr: j.jahr,
            beginn: j.beginn,
            stichtag: j.stichtag,
            schritte,
            naechster_schritt: naechster,
            pruefungen: pr,
            vorschlaege: v,
            termine: {
                let mut t = fristen::termine(
                    &j.r,
                    j.stichtag,
                    w.groessenklasse.klasse.unwrap_or(Klasse::Klein),
                    false,
                );
                // While the size class is open the Feststellung shows the earlier day, as `stand` does
                // (the later day of a small company would be the unsafe side).
                if let (None, Some(t), Some(g)) = (
                    w.groessenklasse.klasse,
                    t.as_mut(),
                    fristen::termine(&j.r, j.stichtag, Klasse::Gross, false),
                ) {
                    t.feststellung = g.feststellung;
                }
                t
            },
            termine_ohne_verschiebung: true,
            groessenklasse: w.groessenklasse,
            jahresabschluss: g,
            feststellung: fest,
            offenlegung: off,
            sperre: match lage {
                Lage::Offen => "offen",
                Lage::Gesperrt => "gesperrt",
                Lage::Berichtigung(_) => "berichtigung",
            }
            .into(),
            bestaetigung,
            aufbewahrung: aufb,
        })
    }
}

/// The `Linear` of a recorded asset, for callers outside (the screens' AfA-Plan).
pub fn linear(a: &Anlage) -> Option<Linear> {
    a.linear()
}

// ---------- read by the Verwaltung ----------

/// What the Verwaltung reads of the year-end of a year (its Fristen in `frist.list`, the
/// calendar, the Ausschüttung): the single record of Feststellung and Offenlegung is here.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct Stand {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub stichtag: NaiveDate,
    /// Of the stored Jahresabschluss; none before it is aufgestellt.
    pub groessenklasse: Option<Klasse>,
    /// Without a stored size class the Feststellung is the earlier day of a larger company.
    pub termine: fristen::Termine,
    pub festgestellt_am: Option<NaiveDate>,
    /// The distribution the Feststellung resolved.
    pub ausschuettung: Option<Betrag>,
    pub offengelegt_am: Option<NaiveDate>,
    /// hinterlegung or veroeffentlichung.
    pub offenlegung_weg: Option<String>,
}

/// None for a year without rule data or Betrieb.
pub async fn stand(ctx: &mut Ctx, jahr: i32) -> Result<Option<Stand>, Error> {
    let Ok(j) = jahr_laden(ctx, jahr, false).await else {
        return Ok(None);
    };
    let klasse: Option<Value> = sqlx::query_scalar(
        "select werte->'groessenklasse'->'klasse' from jahresabschluss where betrieb_id = $1 and jahr = $2 order by version desc limit 1",
    )
    .bind(j.betrieb)
    .bind(jahr)
    .fetch_optional(ctx.db())
    .await?;
    let klasse: Option<Klasse> = klasse.and_then(|v| serde_json::from_value(v).ok());
    let Some(termine) = fristen::termine(&j.r, j.stichtag, klasse.unwrap_or(Klasse::Gross), false) else {
        return Ok(None);
    };
    let fest: Option<(NaiveDate, Betrag)> = sqlx::query_as(
        "select f.beschluss_am, f.ausschuettung from feststellung f join jahresabschluss a on a.id = f.jahresabschluss_id
          where a.betrieb_id = $1 and a.jahr = $2 order by f.erfasst_am desc limit 1",
    )
    .bind(j.betrieb)
    .bind(jahr)
    .fetch_optional(ctx.db())
    .await?;
    let offen: Option<(NaiveDate, String)> = sqlx::query_as(
        "select o.am, o.weg from offenlegung o join jahresabschluss a on a.id = o.jahresabschluss_id
          where a.betrieb_id = $1 and a.jahr = $2 order by o.erfasst_am desc limit 1",
    )
    .bind(j.betrieb)
    .bind(jahr)
    .fetch_optional(ctx.db())
    .await?;
    Ok(Some(Stand {
        jahr,
        stichtag: j.stichtag,
        groessenklasse: klasse,
        termine,
        festgestellt_am: fest.as_ref().map(|f| f.0),
        ausschuettung: fest.map(|f| f.1),
        offengelegt_am: offen.as_ref().map(|o| o.0),
        offenlegung_weg: offen.map(|o| o.1),
    }))
}
