//! Filing 2 (issue #127, ADR 0034): the Zusammenfassende Meldung (§ 18a UStG) as a Meldung. Its
//! lines come from the same Buchungszeilen that feed Kennzahl 41, 21 and 42 of the Voranmeldung
//! (rule data `formulardefinition-zm-*.toml`), summed per USt-IdNr. of the Kunde and kind over the
//! Meldezeitraum of each line's deciding day (§ 18a Abs. 8 UStG, the same day as the Voranmeldung,
//! § 18b UStG; never the payment). Freigabe, Übermittlung by hand, a Meldung filed elsewhere and the
//! Berichtigung are the shared part of [`crate::angaben`] with `meldungsart =
//! 'zusammenfassende_meldung'`. kb umsatzsteuer/zusammenfassende-meldung.md, "Folgen für die
//! Software".

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Datelike, Days, Months, NaiveDate, Utc};
use decuma_buchhaltung::regeln;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_mandant::fristen::{self, Frist, Lage};
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::angaben::{self, Fakten};
use crate::formular::{self, Auswahl, Datei};
use crate::{conflict, internal, tx, validation};

pub const MELDUNGSART: &str = fristen::ZUSAMMENFASSENDE_MELDUNG;
const FORMULAR: &str = "zm";

// ---------- rule data ----------

#[derive(Clone, Debug, Deserialize)]
pub struct Art {
    /// L, S or D: the letter of the kind in the official data set.
    pub schluessel: String,
    pub kennzahl: String,
    /// Counts for the limit of the monthly Meldezeitraum (§ 18a Abs. 1 Satz 2 UStG).
    pub grenze: bool,
    pub bezeichnung: String,
    pub norm: String,
    pub auswahl: Vec<Auswahl>,
}

/// A loaded Formulardefinition of the Zusammenfassende Meldung.
#[derive(Clone, Debug)]
pub struct Definition {
    pub gueltig_ab: NaiveDate,
    pub arten: Vec<Art>,
    pub rundung: String,
    pub datei: Option<Datei>,
}

impl Definition {
    pub fn aus_eintraegen(gueltig_ab: NaiveDate, inhalt: &[Value]) -> Result<Self, String> {
        let (mut arten, mut rundung, mut datei) = (vec![], None, None);
        for v in inhalt {
            match v["typ"].as_str() {
                Some("art") => {
                    arten.push(serde_json::from_value(v.clone()).map_err(|e| format!("{}: {e}", v["schluessel"]))?)
                }
                Some("parameter") if v["schluessel"] == "betrag_rundung" => {
                    rundung = v["wert"].as_str().map(String::from)
                }
                Some("datei") => {
                    let mut v = v.clone();
                    v.as_object_mut().map(|o| o.remove("typ"));
                    datei = Some(serde_json::from_value(v).map_err(|e| format!("datei: {e}"))?)
                }
                t => return Err(format!("{}: typ {t:?}", v["schluessel"])),
            }
        }
        let rundung = rundung.ok_or("no parameter betrag_rundung")?;
        if !["kaufmaennisch", "abschneiden"].contains(&rundung.as_str()) {
            return Err(format!("betrag_rundung: unknown value {rundung}"));
        }
        Ok(Self {
            gueltig_ab,
            arten,
            rundung,
            datei,
        })
    }

    fn art(&self, a: &str) -> Option<&Art> {
        self.arten.iter().find(|x| x.schluessel == a)
    }

    /// A line's sum in full euros (the data set takes no cents).
    pub fn euro(&self, b: Betrag) -> Betrag {
        let s = if self.rundung == "abschneiden" {
            RoundingStrategy::ToZero
        } else {
            RoundingStrategy::MidpointAwayFromZero
        };
        b.round_dp_with_strategy(0, s)
    }
}

// ---------- pure core ----------

/// One Buchungszeile behind a line: its signed Bemessungsgrundlage and the USt-IdNr. of the Kunde.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmPosten")]
pub struct Posten {
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    pub text: String,
    /// The deciding day of the Meldezeitraum.
    pub meldedatum: NaiveDate,
    /// L, S or D.
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    /// As on the Rechnung, else the Geschäftspartner of the Buchung; none: a Rückfrage.
    pub ust_idnr: Option<String>,
    #[serde(skip)]
    pub erstellt_am: Option<DateTime<Utc>>,
    /// The Geschäftspartner holds a valid confirmation of this number (§ 18e UStG).
    #[serde(skip)]
    pub bestaetigt: bool,
}

/// The Buchungszeilen of `zeilen` that make a line, with their kind (the Auswahl of the kind, as
/// the Voranmeldung counts its Kennzahl).
pub fn auswaehlen(def: &Definition, zeilen: &[formular::Zeile]) -> Vec<(usize, String, Betrag)> {
    let e = formular::Eingabe {
        von: NaiveDate::MIN,
        bis: NaiveDate::MAX,
        zeilen,
        datum_wechsel: None,
        berichtigt: false,
        sondervorauszahlung: None,
        sprache: Sprache::De,
        eingaben: Default::default(),
    };
    zeilen
        .iter()
        .enumerate()
        .filter_map(|(i, z)| {
            def.arten.iter().find_map(|a| {
                a.auswahl
                    .iter()
                    .find(|x| formular::zaehlt(z, x, &e))
                    .map(|x| (i, a.schluessel.clone(), formular::vorzeichen(z, x)))
            })
        })
        .collect()
}

/// One Meldung: its months (first days) and its first and last day.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Periode {
    pub monate: Vec<NaiveDate>,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    /// Monthly because the Warenlieferungen crossed the limit (now or in one of the four quarters before).
    pub monatlich_wegen_grenze: bool,
}

fn quartalsanfang(d: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(d.year(), d.month0() / 3 * 3 + 1, 1).expect("quarter")
}

fn monatsende(m: NaiveDate) -> NaiveDate {
    m.with_day(1).expect("day 1") + Months::new(1) - Days::new(1)
}

impl Periode {
    /// `2026-Q4` for a quarter, `2026-05` for a month or for the months reported together after
    /// the month of the crossing (its last month).
    pub fn kennung(&self) -> String {
        let letzter = *self.monate.last().expect("a month");
        if self.monate.len() == 3 {
            format!("{}-Q{}", letzter.year(), letzter.month0() / 3 + 1)
        } else {
            letzter.format("%Y-%m").to_string()
        }
    }
    pub fn name(&self) -> String {
        format!("zm-{}", self.kennung())
    }
    pub fn bezeichnung(&self, sp: Sprache) -> String {
        let letzter = *self.monate.last().expect("a month");
        let j = letzter.year();
        if self.monate.len() == 3 {
            let q = letzter.month0() / 3 + 1;
            return tx(
                sp,
                format!("Zusammenfassende Meldung Q{q} {j}"),
                format!("Zusammenfassende Meldung {q}. Quartal {j}"),
            );
        }
        let namen: Vec<String> = self
            .monate
            .iter()
            .map(|m| match sp {
                Sprache::De => crate::MONATE[m.month0() as usize].to_string(),
                Sprache::En => m.format("%B").to_string(),
            })
            .collect();
        tx(
            sp,
            format!("Zusammenfassende Meldung {} {j}", namen.join(" and ")),
            format!("Zusammenfassende Meldung {} {j}", namen.join(" und ")),
        )
    }
    /// The day a line counts in: its deciding day; a service of a monthly filer in the last month
    /// of its quarter (§ 18a Abs. 2 Satz 2 UStG).
    fn enthaelt(&self, p: &Posten) -> bool {
        let tag = if p.art == "S" {
            monatsende(quartalsanfang(p.meldedatum) + Months::new(2))
        } else {
            p.meldedatum
        };
        self.von <= tag && tag <= self.bis
    }
}

/// The Meldungen of a year from the Warenlieferungen and Dreiecksgeschäfte per month (first day,
/// exact sum; also the four quarters before the year): quarterly, unless the limit is crossed in
/// the quarter ([`fristen::zm_quartal`]) or was crossed in one of the four quarters before (then
/// every month of the quarter; § 18a Abs. 1 Satz 2 and 3 UStG).
pub fn perioden(jahr: i32, waren: &BTreeMap<NaiveDate, Betrag>, regel: &fristen::Regel) -> Result<Vec<Periode>, Error> {
    let grenze = regel
        .eintraege
        .iter()
        .find(|e| e.schluessel == "grenze_warenlieferungen")
        .and_then(|e| e.betrag)
        .ok_or_else(|| internal("grenze_warenlieferungen"))?;
    let monat = |m: NaiveDate| waren.get(&m).copied().unwrap_or_default();
    let quartal = |q: NaiveDate| (0..3).map(|i| monat(q + Months::new(i))).sum::<Betrag>();
    let mut out = Vec::new();
    for q in 0..4 {
        let anfang = NaiveDate::from_ymd_opt(jahr, q * 3 + 1, 1).expect("quarter");
        let monate: Vec<(NaiveDate, Betrag)> = (0..3).map(|i| anfang + Months::new(i)).map(|m| (m, monat(m))).collect();
        if (1..=4).any(|k| quartal(anfang - Months::new(3 * k)) > grenze) {
            out.extend(monate.iter().map(|(m, _)| Periode {
                monate: vec![*m],
                von: *m,
                bis: monatsende(*m),
                monatlich_wegen_grenze: true,
            }));
            continue;
        }
        let (ueber, ms) = fristen::zm_quartal(&monate, regel)?;
        out.extend(ms.into_iter().map(|(monate, bis)| Periode {
            von: monate[0],
            monate,
            bis,
            monatlich_wegen_grenze: ueber.is_some(),
        }));
    }
    Ok(out)
}

/// The Meldungen that are due: a Meldezeitraum with at least one reportable turnover (Abschnitt
/// 18a.1 Abs. 1 Satz 6 UStAE: none without, no Nullmeldung; fristen-zm-006).
pub fn mit_posten<'a>(perioden: &'a [Periode], posten: &[Posten]) -> Vec<&'a Periode> {
    perioden
        .iter()
        .filter(|p| posten.iter().any(|x| p.enthaelt(x)))
        .collect()
}

/// One line of the Meldung: a USt-IdNr. and a kind with the sum of its Buchungszeilen.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmZeile")]
pub struct Zeile {
    pub ust_idnr: String,
    /// L, S or D.
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    pub exakt: Betrag,
    /// In full euros, as reported; may be negative or zero (Abschnitt 18a.4 UStAE).
    #[serde(rename = "amount")]
    pub betrag: Betrag,
    /// Every USt-IdNr. of the line holds a valid confirmation (§ 18e UStG).
    pub bestaetigt: bool,
    pub posten: Vec<Posten>,
}

/// The key of a line in the values of the Meldungsstand.
pub fn schluessel(ust_idnr: &str, art: &str) -> String {
    format!("{ust_idnr}:{art}")
}

/// Normalises a USt-IdNr. as typed (spaces dropped, upper case); empty is none.
pub fn ustid(s: Option<&str>) -> Option<String> {
    let n: String = s?
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    (!n.is_empty()).then_some(n)
}

/// Sums the Posten of one Meldung per USt-IdNr. and kind (credit notes netted, negative and zero
/// sums kept); Posten without a USt-IdNr. come back apart (where they do not cancel to zero per
/// kind), they make no line.
pub fn zeilen(def: &Definition, posten: &[Posten]) -> (Vec<Zeile>, Vec<Posten>) {
    let mut by: BTreeMap<(String, String), Vec<Posten>> = BTreeMap::new();
    let mut ohne = Vec::new();
    for p in posten {
        match &p.ust_idnr {
            Some(u) => by.entry((u.clone(), p.art.clone())).or_default().push(p.clone()),
            None => ohne.push(p.clone()),
        }
    }
    // A turnover and its Storno without a USt-IdNr. cancel: only a sum left per kind asks.
    ohne.retain(|p: &Posten| {
        let a = &p.art;
        !posten
            .iter()
            .filter(|x| x.ust_idnr.is_none() && &x.art == a)
            .map(|x| x.betrag)
            .sum::<Betrag>()
            .is_zero()
    });
    let zeilen = by
        .into_iter()
        .map(|((ust_idnr, art), posten)| {
            let exakt: Betrag = posten.iter().map(|p| p.betrag).sum();
            Zeile {
                bezeichnung: def.art(&art).map(|a| a.bezeichnung.clone()).unwrap_or_default(),
                betrag: def.euro(exakt),
                bestaetigt: posten.iter().all(|p| p.bestaetigt),
                exakt,
                ust_idnr,
                art,
                posten,
            }
        })
        .collect();
    (zeilen, ohne)
}

/// The values of the lines: key to amount in full euros.
pub fn werte(zeilen: &[Zeile]) -> BTreeMap<String, String> {
    zeilen
        .iter()
        .map(|z| (schluessel(&z.ust_idnr, &z.art), z.betrag.normalize().to_string()))
        .collect()
}

/// What a version transmits: every line for the first, for a Berichtigung only the lines that
/// changed against the transmitted values, a line no longer computed as "0" (a wrong USt-IdNr. or
/// kind is cancelled with the amount 0 and the right line reported anew; BZSt, Berichtigung).
pub fn meldezeilen(
    gesendet: Option<&BTreeMap<String, String>>,
    werte: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let Some(alt) = gesendet else {
        return werte.clone();
    };
    let mut out: BTreeMap<String, String> = werte
        .iter()
        .filter(|(k, v)| alt.get(*k) != Some(*v))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for k in alt.keys().filter(|k| !werte.contains_key(*k)) {
        out.insert(k.clone(), "0".into());
    }
    out
}

// ---------- reading the records ----------

async fn definition(ctx: &mut Ctx, tag: NaiveDate) -> Result<Definition, Error> {
    let v = regeln::version(ctx, "formulardefinition", FORMULAR, tag)
        .await
        .map_err(|_| {
            validation(
                format!("no Formulardefinition of the Zusammenfassende Meldung is loaded for {tag}"),
                format!(
                    "Für den {} ist keine Formulardefinition der Zusammenfassenden Meldung geladen.",
                    Sprache::De.tag(tag)
                ),
            )
            .next("File the Zusammenfassende Meldung in Mein ELSTER directly.")
            .next_de("Gib die Zusammenfassende Meldung direkt in Mein ELSTER ab.")
        })?;
    Definition::aus_eintraegen(v.gueltig_ab, &v.inhalt).map_err(internal)
}

async fn frist_regel(ctx: &mut Ctx, tag: NaiveDate) -> Result<fristen::Regel, Error> {
    let v = regeln::version(ctx, "frist", MELDUNGSART, tag).await?;
    Ok(fristen::Regel {
        quelle_url: v.quelle_url,
        eintraege: serde_json::from_value(Value::Array(v.inhalt)).map_err(internal)?,
    })
}

/// The Posten of a range: the selected Buchungszeilen with the USt-IdNr. of their Kunde. A range
/// before the first Steuerschlüssel version holds none.
async fn posten_von(ctx: &mut Ctx, def: &Definition, von: NaiveDate, bis: NaiveDate) -> Result<Vec<Posten>, Error> {
    let zeilen = match crate::zeilen(ctx, &fristen::Zeitraum { von, bis }, None).await {
        Ok(z) => z,
        Err(e) if e.code == Code::Validation => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let gewaehlt = auswaehlen(def, &zeilen);
    let ids: Vec<Uuid> = gewaehlt.iter().map(|(i, _, _)| zeilen[*i].buchung_id).collect();
    type Row = (Uuid, DateTime<Utc>, Option<String>, Option<String>, Option<String>);
    // The USt-IdNr. as the Rechnung states it, else the Geschäftspartner's; a Storno takes its
    // original's. The confirmation is the Geschäftspartner's newest one, for that number.
    let rows: Vec<Row> = sqlx::query_as(
        "select b.id, b.erstellt_am,
                coalesce(nullif(trim(r.kunde->>'ust_idnr'), ''), nullif(trim(g.ust_idnr), '')),
                g.ustid_pruefung->>'result', g.ustid_pruefung->>'ust_idnr'
           from buchung b
           left join lateral (select x.kunde, x.kunde_id from rechnung x where x.buchung_id in (b.id, b.storno_von)
                               order by x.buchung_id = b.id desc limit 1) r on true
           left join buchung_partner bp on bp.buchung_id = coalesce(b.storno_von, b.id)
           left join geschaeftspartner g on g.id = coalesce(r.kunde_id, bp.geschaeftspartner_id)
          where b.id = any($1)",
    )
    .bind(&ids)
    .fetch_all(ctx.db())
    .await?;
    let by: BTreeMap<Uuid, Row> = rows.into_iter().map(|r| (r.0, r)).collect();
    Ok(gewaehlt
        .into_iter()
        .filter_map(|(i, art, betrag)| {
            let z = &zeilen[i];
            let r = by.get(&z.buchung_id);
            let ust_idnr = ustid(r.and_then(|r| r.2.as_deref()));
            let bestaetigt = r.is_some_and(|r| {
                r.3.as_deref() == Some("bestaetigt") && ustid(r.4.as_deref()) == ust_idnr && ust_idnr.is_some()
            });
            Some(Posten {
                buchung_id: z.buchung_id,
                nummer: z.nummer,
                datum: z.datum,
                text: z.text.clone(),
                meldedatum: z.meldedatum?,
                art,
                betrag,
                ust_idnr,
                erstellt_am: r.map(|r| r.1),
                bestaetigt,
            })
        })
        .collect())
}

/// Everything of a year: the definition, the Meldungen and the Posten of the year.
struct Jahr {
    def: Definition,
    perioden: Vec<Periode>,
    posten: Vec<Posten>,
}

/// Once per query: filing.list, frist.list and every Meldung of the year read the same year (#226).
async fn jahr(ctx: &mut Ctx, jahr: i32) -> Result<std::sync::Arc<Jahr>, Error> {
    let key = format!("decuma_meldung::zm::jahr {jahr}");
    if let Some(j) = ctx.memo::<std::sync::Arc<Jahr>>(&key) {
        return Ok((*j).clone());
    }
    let j = std::sync::Arc::new(jahr_rechnen(ctx, jahr).await?);
    ctx.memo_put(key, j.clone());
    Ok(j)
}

async fn jahr_rechnen(ctx: &mut Ctx, jahr: i32) -> Result<Jahr, Error> {
    let anfang = NaiveDate::from_ymd_opt(jahr, 1, 1).ok_or_else(|| validation("year", "Jahr"))?;
    let ende = NaiveDate::from_ymd_opt(jahr, 12, 31).expect("year");
    let def = definition(ctx, anfang).await?;
    let regel = frist_regel(ctx, anfang).await?;
    let vorjahr = posten_von(ctx, &def, anfang - Months::new(12), anfang - Days::new(1)).await?;
    let posten = posten_von(ctx, &def, anfang, ende).await?;
    let mut waren: BTreeMap<NaiveDate, Betrag> = BTreeMap::new();
    for p in vorjahr.iter().chain(&posten) {
        if def.art(&p.art).is_some_and(|a| a.grenze) {
            *waren.entry(p.meldedatum.with_day(1).expect("day 1")).or_default() += p.betrag;
        }
    }
    Ok(Jahr {
        perioden: perioden(jahr, &waren, &regel)?,
        def,
        posten,
    })
}

/// A difference between this Meldung's lines and a transmitted Voranmeldung of the same quarter.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmAbgleich")]
pub struct Abgleich {
    /// The Voranmeldung (`ustva-2026-10`).
    pub voranmeldung: String,
    pub kennzahl: String,
    /// L, S or D.
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "transmitted")]
    pub uebermittelt: Option<String>,
    pub berechnet: Option<String>,
    /// The Buchungen recorded after that Voranmeldung was transmitted.
    pub buchungen: Vec<i64>,
}

struct Stand {
    meldung: String,
    p: Periode,
    def: Definition,
    zeilen: Vec<Zeile>,
    ohne_ustid: Vec<Posten>,
    werte: BTreeMap<String, String>,
    meldezeilen: BTreeMap<String, String>,
    stand: Value,
    hash: Vec<u8>,
    f: Fakten,
    ust_idnr: Option<String>,
    frist: Option<Frist>,
    abgleich: Vec<Abgleich>,
    /// A Berichtigung: the day the error showed (the first Buchung after the Übermittlung) and the
    /// last day to correct (§ 18a Abs. 10 UStG: within one month).
    erkannt_am: Option<NaiveDate>,
}

impl Stand {
    fn zustand(&self) -> &'static str {
        if self.f.bereits_uebermittelt() {
            "uebermittelt"
        } else if self.f.gueltige(&self.hash).is_some() {
            "freigegeben"
        } else if !self.f.gesendet.is_empty() {
            "berichtigung_noetig"
        } else {
            "entwurf"
        }
    }
    fn summe(&self) -> Betrag {
        self.zeilen.iter().map(|z| z.betrag).sum()
    }
}

fn keine_meldung(meldung: &str) -> Error {
    validation(
        format!("{meldung} is not a Zusammenfassende Meldung of this Mandant: a Meldezeitraum without reportable turnover has none"),
        "Für diesen Zeitraum gibt es keine Zusammenfassende Meldung: ohne meldepflichtigen Umsatz ist keine abzugeben.",
    )
    .next("List the Meldungen (filing.list).")
    .next_de("Öffne die Meldungen unter Steuern > Meldungen.")
}

async fn stand(ctx: &mut Ctx, meldung: &str) -> Result<Stand, Error> {
    let jahr_nr: i32 = meldung
        .strip_prefix("zm-")
        .and_then(|r| r.get(..4))
        .and_then(|j| j.parse().ok())
        .ok_or_else(|| keine_meldung(meldung))?;
    let j = jahr(ctx, jahr_nr).await?;
    let p = j
        .perioden
        .iter()
        .find(|p| p.name().eq_ignore_ascii_case(meldung))
        .cloned()
        .ok_or_else(|| keine_meldung(meldung))?;
    let meldung = p.name();
    let st = regeln::status(ctx, p.von).await?;
    if st.kleinunternehmer && regeln::status(ctx, p.bis).await?.kleinunternehmer {
        return Err(Error::new(
            Code::NotAllowed,
            "a Kleinunternehmer files no Zusammenfassende Meldung (§ 18a Abs. 4 UStG)",
        )
        .de("Als Kleinunternehmer gibst du keine Zusammenfassende Meldung ab (§ 18a Abs. 4 UStG).")
        .next("Nothing to file; the status is in Steuern > Einstellungen.")
        .next_de("Nichts abzugeben; den Status siehst du unter Steuern > Einstellungen."));
    }
    let posten: Vec<Posten> = j.posten.iter().filter(|x| p.enthaelt(x)).cloned().collect();
    let gesendet = angaben::gesendet(ctx, &meldung).await?;
    if posten.is_empty() && gesendet.is_empty() {
        return Err(keine_meldung(&meldung));
    }
    let (zeilen, ohne_ustid) = zeilen(&j.def, &posten);
    let werte = werte(&zeilen);
    let version = angaben::version(&gesendet, &json!(werte));
    let basis: Option<BTreeMap<String, String>> = gesendet
        .iter()
        .rev()
        .find(|g| g.version < version)
        .and_then(|g| serde_json::from_value(g.stand["werte"].clone()).ok());
    let meldezeilen = meldezeilen(basis.as_ref(), &werte);
    let ust_idnr: Option<String> = ustid(
        sqlx::query_scalar::<_, Option<String>>("select ust_idnr from mandant")
            .fetch_one(ctx.db())
            .await?
            .as_deref(),
    );
    let mut stand = json!({
        "v": 1,
        "meldungsart": MELDUNGSART,
        "formular": { "kennung": FORMULAR, "gueltig_ab": j.def.gueltig_ab },
        "ust_idnr": ust_idnr,
        "zeitraum": p.kennung(),
        "monate": p.monate.iter().map(|m| m.format("%Y-%m").to_string()).collect::<Vec<_>>(),
        "version": version,
        "berichtigung": version > 1,
        "werte": werte,
        "meldezeilen": meldezeilen,
    });
    if let Some(d) = crate::elster::declarant(ctx, None, p.bis, true).await? {
        stand["declarant"] = d;
    }
    let hash = crate::hash(&stand);
    let f = Fakten::laden(ctx, &meldung, gesendet, version, &hash).await?;
    let mut frist =
        match fristen::zm_frist_der_meldung(ctx, fristen::Zeitraum { von: p.von, bis: p.bis }, p.kennung()).await {
            Ok(x) => Some(x),
            Err(e) if matches!(e.code, Code::NotFound | Code::Validation) => None,
            Err(e) => return Err(e),
        };
    // Transmitted once, the Frist was met (or missed once); a Berichtigung has its own month.
    if let Some(x) = frist.as_mut()
        && !f.gesendet.is_empty()
    {
        x.clear_consequence();
    }
    let erkannt_am = match f.gesendet.last() {
        Some(g) if !f.bereits_uebermittelt() => {
            let seit = g.erfasst_am.unwrap_or(DateTime::<Utc>::MIN_UTC);
            posten
                .iter()
                .filter_map(|x| x.erstellt_am)
                .filter(|t| *t > seit)
                .min()
                .map(|t| t.date_naive())
                .or(Some(ctx.heute()))
        }
        _ => None,
    };
    let abgleich = abgleich(ctx, &j, &p).await?;
    Ok(Stand {
        meldung,
        p,
        def: j.def.clone(),
        zeilen,
        ohne_ustid,
        werte,
        meldezeilen,
        stand,
        hash,
        f,
        ust_idnr,
        frist,
        abgleich,
        erkannt_am,
    })
}

/// The check against the Voranmeldungen of the same quarter (kb "Folgen für die Software" Nr. 4,
/// BZSt: the reported turnovers are compared with the Voranmeldungen). The lines and a Kennzahl
/// computed now come from the same Buchungszeilen; they differ only from a Voranmeldung
/// transmitted before a Buchung changed its period.
async fn abgleich(ctx: &mut Ctx, j: &Jahr, p: &Periode) -> Result<Vec<Abgleich>, Error> {
    let q = quartalsanfang(p.von);
    let q_bis = monatsende(q + Months::new(2));
    let v = crate::Verlauf::laden(ctx).await?;
    let mut out = Vec::new();
    for z in crate::zeitraeume(&v, q.year()) {
        if z.bis < q || z.von > q_bis {
            continue;
        }
        let name = crate::name(&z);
        let s = match crate::stand(ctx, &name).await {
            Ok(s) => s,
            Err(e) if e.code == Code::Internal => return Err(e),
            Err(_) => continue,
        };
        let Some(g) = s.gesendet.last() else { continue };
        for a in &j.def.arten {
            let (alt, neu) = (g.werte.get(&a.kennzahl).cloned(), s.b.werte.get(&a.kennzahl).cloned());
            let zahl = |x: &Option<String>| x.as_deref().and_then(|x| x.parse::<Betrag>().ok()).unwrap_or_default();
            if zahl(&alt) == zahl(&neu) {
                continue;
            }
            let buchungen: BTreeSet<i64> = j
                .posten
                .iter()
                .filter(|x| x.art == a.schluessel && z.von <= x.meldedatum && x.meldedatum <= z.bis)
                .filter(|x| x.erstellt_am.is_some_and(|t| t.date_naive() >= g.uebermittelt_am))
                .map(|x| x.nummer)
                .collect();
            out.push(Abgleich {
                voranmeldung: name.clone(),
                kennzahl: a.kennzahl.clone(),
                art: a.schluessel.clone(),
                uebermittelt: alt,
                berechnet: neu,
                buchungen: buchungen.into_iter().collect(),
            });
        }
    }
    Ok(out)
}

// ---------- what blocks the Freigabe ----------

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmSchritt")]
pub struct Schritt {
    pub code: String,
    pub text: String,
    pub href: Option<String>,
}

fn schritt(code: &str, text: String, href: Option<String>) -> Schritt {
    Schritt {
        code: code.into(),
        text,
        href,
    }
}

fn route(meldung: &str) -> String {
    format!("/steuern/{meldung}")
}

fn nummern(n: impl IntoIterator<Item = i64>) -> String {
    n.into_iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ")
}

/// The first thing that keeps the Freigabe, as a step and as the refusal of `freigeben`.
fn fehlt(s: &Stand, sp: Sprache) -> Option<(Schritt, Error)> {
    if !s.ohne_ustid.is_empty() {
        // Each Buchung with its text, which names the Rechnung (number and Kunde).
        let n = s
            .ohne_ustid
            .iter()
            .map(|p| format!("{} ({})", p.nummer, p.text))
            .collect::<Vec<_>>()
            .join(", ");
        let e = conflict(
            format!(
                "a turnover that belongs in the Zusammenfassende Meldung has no USt-IdNr. of the Kunde (Buchung {n}); the Meldung cannot be released"
            ),
            format!(
                "Für einen Umsatz der Zusammenfassenden Meldung fehlt die USt-IdNr. des Kunden (Buchung {n}); so kann die Meldung nicht freigegeben werden."
            ),
            "Enter the USt-IdNr. at the Kunde (Einnahmen > Kunden).",
            "USt-IdNr. beim Kunden eintragen",
        );
        let text = tx(
            sp,
            format!("Enter the USt-IdNr. of the Kunde of Buchung {n}."),
            format!("Trag die USt-IdNr. des Kunden von Buchung {n} ein."),
        );
        return Some((schritt("ustidnr_fehlt", text, Some("/einnahmen/kunden".into())), e));
    }
    if let Some(a) = s.abgleich.first() {
        let b = if a.buchungen.is_empty() {
            String::new()
        } else {
            format!(" (Buchung {})", nummern(a.buchungen.iter().copied()))
        };
        let (alt, neu) = (
            a.uebermittelt.clone().unwrap_or("0".into()),
            a.berechnet.clone().unwrap_or("0".into()),
        );
        let quartal = s.p.bezeichnung(Sprache::De);
        let eur = |x: &str| Sprache::De.eur(x.parse::<Betrag>().unwrap_or_default());
        let (alt_de, neu_de) = (eur(&alt), eur(&neu));
        let e = conflict(
            format!(
                "the lines of kind {} do not match Kennzahl {} of the transmitted {}: transmitted {alt}, computed now {neu}{b}",
                a.art, a.kennzahl, a.voranmeldung
            ),
            format!(
                "Die Zeilen der Art {} passen nicht zu Kennzahl {} der übermittelten Voranmeldung {} ({quartal}): übermittelt {alt_de}, jetzt {neu_de}{b}.",
                a.art, a.kennzahl, a.voranmeldung
            ),
            "Correct the Buchungen, or file a berichtigte Voranmeldung for that period.",
            "Buchungen korrigieren oder die Voranmeldung dieses Zeitraums berichtigen",
        );
        let text = tx(
            sp,
            format!(
                "Kennzahl {} of {} differs from these lines{b}: correct the Buchungen or the Voranmeldung.",
                a.kennzahl, a.voranmeldung
            ),
            format!(
                "Kennzahl {} der Voranmeldung {} weicht von diesen Zeilen ab{b}: Buchungen korrigieren oder die Voranmeldung berichtigen.",
                a.kennzahl, a.voranmeldung
            ),
        );
        return Some((schritt("abgleich", text, Some(route(&a.voranmeldung))), e));
    }
    if s.ust_idnr.is_none() {
        let e = conflict(
            "the Mandant has no USt-IdNr.; the Zusammenfassende Meldung is filed under it",
            "Die USt-IdNr. fehlt; die Zusammenfassende Meldung wird unter ihr abgegeben.",
            "Enter the USt-IdNr. in Konto > Unternehmen.",
            "USt-IdNr. in Konto > Unternehmen eintragen",
        );
        let text = tx(
            sp,
            "Enter your USt-IdNr. in Konto > Unternehmen.",
            "Trag deine USt-IdNr. unter Konto > Unternehmen ein.",
        );
        return Some((schritt("ustidnr_eigene", text, Some("/konto/unternehmen".into())), e));
    }
    // internal (ADR 0034, D-262 gate): months reported together after the crossing of the limit,
    // and a first Meldung whose every line is 0 (rule 170045001 of ZMDO), are open in the kb.
    let ungeklaert = s.p.monate.len() == 2 || (s.f.version == 1 && s.zeilen.iter().all(|z| z.betrag.is_zero()));
    if ungeklaert {
        let e = conflict(
            "this Zusammenfassende Meldung cannot be released here; file it in Mein ELSTER directly",
            "Diese Zusammenfassende Meldung kann hier nicht freigegeben werden; gib sie direkt in Mein ELSTER ab.",
            "File it in Mein ELSTER and record it here as filed elsewhere.",
            "In Mein ELSTER abgeben und hier als extern abgegeben erfassen",
        );
        let text = tx(
            sp,
            "File this Meldung in Mein ELSTER directly and record it here as filed elsewhere.",
            "Gib diese Meldung direkt in Mein ELSTER ab und erfasse sie hier als extern abgegeben.",
        );
        return Some((schritt("extern", text, Some(route(&s.meldung))), e));
    }
    None
}

fn naechster_schritt(s: &Stand, sp: Sprache) -> Schritt {
    if s.f.bereits_uebermittelt() {
        return schritt(
            "keiner",
            tx(
                sp,
                "Transmitted. It triggers no payment.",
                "Übermittelt. Die Zusammenfassende Meldung löst keine Zahlung aus.",
            ),
            None,
        );
    }
    if let Some((x, _)) = fehlt(s, sp) {
        return x;
    }
    let bis = match (s.erkannt_am, &s.frist) {
        (Some(e), _) => Some(e + Months::new(1)),
        (None, Some(f)) if s.f.gesendet.is_empty() => Some(f.abgabe_bis),
        _ => None,
    };
    let bis = bis.map(|d| tx(sp, format!(" by {}", sp.tag(d)), format!(" bis {}", sp.tag(d))));
    let bis = bis.unwrap_or_default();
    match s.zustand() {
        "freigegeben" => schritt(
            "uebermitteln",
            tx(
                sp,
                format!("Enter the lines in Mein ELSTER{bis} and record the Transferticket."),
                format!("Zeilen{bis} in Mein ELSTER eintragen und das Transferticket hier eintragen."),
            ),
            Some(format!("{}/freigabe", route(&s.meldung))),
        ),
        "berichtigung_noetig" => schritt(
            "berichtigen",
            tx(
                sp,
                format!(
                    "A line changed since the Übermittlung: release the berichtigte Meldung{bis} (§ 18a Abs. 10 UStG, within one month)."
                ),
                format!(
                    "Eine Zeile hat sich seit der Übermittlung geändert: berichtigte Meldung{bis} freigeben (§ 18a Abs. 10 UStG, binnen eines Monats)."
                ),
            ),
            Some(format!("{}/freigabe", route(&s.meldung))),
        ),
        _ => schritt(
            "freigeben",
            tx(
                sp,
                format!("Check the lines and release{bis}."),
                format!("Zeilen prüfen und{bis} freigeben."),
            ),
            Some(format!("{}/freigabe", route(&s.meldung))),
        ),
    }
}

fn warnen(ctx: &mut Ctx, s: &Stand) {
    for z in s.zeilen.iter().filter(|z| !z.bestaetigt) {
        ctx.warn(
            "ust_idnr_not_confirmed",
            &format!(
                "USt-IdNr. {} is not confirmed. {}",
                z.ust_idnr,
                decuma_buchhaltung::partner::FOLGE_EN
            ),
            &format!(
                "Die USt-IdNr. {} ist nicht bestätigt. {}",
                z.ust_idnr,
                decuma_buchhaltung::partner::FOLGE_DE
            ),
        );
    }
    if s.p.monatlich_wegen_grenze {
        ctx.warn(
            "threshold_exceeded",
            "The Warenlieferungen and Dreiecksgeschäfte exceeded 50,000 euros in a quarter: the Zusammenfassende Meldung is monthly (§ 18a Abs. 1 Satz 2 and 3 UStG); services are reported with the last month of the quarter.",
            "Die Warenlieferungen und Dreiecksgeschäfte lagen in einem Quartal über 50.000 Euro: Die Zusammenfassende Meldung ist monatlich abzugeben (§ 18a Abs. 1 Satz 2 und 3 UStG); sonstige Leistungen stehen in der Meldung des letzten Quartalsmonats.",
        );
    }
}

// ---------- the Meldung ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "ZmPayload")]
pub struct ZmPayload {
    /// `zm-2026-Q4`, `zm-2026-05`.
    pub meldung: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmFreigabe")]
pub struct FreigabeInfo {
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub version: i32,
    pub hash: String,
    /// gueltig, verbraucht, verfallen.
    #[serde(rename = "state")]
    pub zustand: String,
    pub am: DateTime<Utc>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmVersion")]
pub struct Gesendet {
    pub version: i32,
    /// von_hand or extern.
    pub weg: String,
    pub transferticket: Option<String>,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: Option<NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmMeldezeile")]
pub struct Meldezeile {
    pub ust_idnr: String,
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "amount")]
    pub betrag: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Zusammenfassende {
    pub meldung: String,
    #[serde(rename = "name")]
    pub bezeichnung: String,
    /// `2026-Q4`, `2026-05`.
    #[serde(rename = "period")]
    pub zeitraum: String,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    /// 1, then one more per Berichtigung.
    pub version: i32,
    /// entwurf, freigegeben, uebermittelt, berichtigung_noetig.
    #[serde(rename = "state")]
    pub zustand: String,
    /// One line per USt-IdNr. and kind, each with its Buchungen.
    #[serde(rename = "rows")]
    pub zeilen: Vec<Zeile>,
    /// The sum of the reported amounts; no payment follows.
    #[serde(rename = "total")]
    pub summe: Betrag,
    /// Turnovers without a USt-IdNr. of the Kunde: a Rückfrage that blocks the Freigabe.
    pub ohne_ustid: Vec<Posten>,
    /// What this version transmits (a Berichtigung: only the changed lines, a removed one as 0).
    pub meldezeilen: Vec<Meldezeile>,
    pub abgleich: Vec<Abgleich>,
    /// The Meldungsstand the Freigabe binds, and its hash.
    pub stand: Value,
    pub stand_hash: String,
    pub frist: Option<Frist>,
    /// A Berichtigung: the day the change showed and the last day to correct.
    pub erkannt_am: Option<NaiveDate>,
    pub berichtigung_bis: Option<NaiveDate>,
    #[serde(rename = "release")]
    pub freigabe: Option<FreigabeInfo>,
    #[serde(rename = "release_missing", alias = "freigabe_fehlt")]
    pub freigabe_fehlt: Option<Schritt>,
    #[serde(rename = "transmitted")]
    pub uebermittelt: Vec<Gesendet>,
    pub wege: Vec<crate::befehle::Weg>,
    /// The input sheet was opened for a transmission by hand and nothing is recorded yet.
    pub begun_by_hand: bool,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Schritt,
}

fn meldezeilen_liste(m: &BTreeMap<String, String>) -> Vec<Meldezeile> {
    m.iter()
        .map(|(k, v)| {
            let (u, a) = k.rsplit_once(':').unwrap_or((k, ""));
            Meldezeile {
                ust_idnr: u.into(),
                art: a.into(),
                betrag: v.clone(),
            }
        })
        .collect()
}

fn ausgeben(s: Stand, wege: Vec<crate::befehle::Weg>, begun_by_hand: bool, sp: Sprache) -> Zusammenfassende {
    Zusammenfassende {
        wege,
        begun_by_hand,
        bezeichnung: s.p.bezeichnung(sp),
        zeitraum: s.p.kennung(),
        von: s.p.von,
        bis: s.p.bis,
        version: s.f.version,
        zustand: s.zustand().into(),
        summe: s.summe(),
        meldezeilen: meldezeilen_liste(&s.meldezeilen),
        stand_hash: hex::encode(&s.hash),
        berichtigung_bis: s.erkannt_am.map(|e| e + Months::new(1)),
        freigabe: s.f.freigabe.as_ref().map(|x| FreigabeInfo {
            freigabe_id: x.id,
            version: x.version,
            hash: hex::encode(&x.hash),
            zustand: s.f.freigabe_zustand(&s.hash).unwrap_or_default().into(),
            am: x.am,
        }),
        freigabe_fehlt: fehlt(&s, sp).map(|x| x.0),
        uebermittelt: s
            .f
            .gesendet
            .iter()
            .map(|g| Gesendet {
                version: g.version,
                weg: g.weg.clone(),
                transferticket: g.transferticket.clone(),
                uebermittelt_am: g.uebermittelt_am,
            })
            .collect(),
        naechster_schritt: naechster_schritt(&s, sp),
        frist: s.frist,
        erkannt_am: s.erkannt_am,
        abgleich: s.abgleich,
        stand: s.stand,
        ohne_ustid: s.ohne_ustid,
        zeilen: s.zeilen,
        meldung: s.meldung,
    }
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "zusammenfassende_meldung.get";
    const DESCRIPTION: &'static str = "The Zusammenfassende Meldung of a Meldezeitraum: one line per USt-IdNr. of the Kunde and kind (Lieferung, sonstige Leistung, Dreiecksgeschäft) with the Buchungen behind it, computed from the Buchungen that feed Kennzahl 41, 21 and 42 of the Voranmeldung; the check against the transmitted Voranmeldungen of the quarter, the Frist, the Meldungsstand and its hash, the Freigabe, and after an Übermittlung the lines of a Berichtigung.";
    const KIND: Kind = Kind::Query;
    type Payload = ZmPayload;
    type Output = Zusammenfassende;
    async fn handle(p: ZmPayload, ctx: &mut Ctx) -> Result<Zusammenfassende, Error> {
        let s = stand(ctx, &p.meldung).await?;
        warnen(ctx, &s);
        for (code, en, de) in crate::eric::notices(ctx, MELDUNGSART, &s.meldung, s.p.von, s.p.bis).await? {
            ctx.warn(code, &en, &de);
        }
        let mut wege = vec![crate::eric::way(ctx, &decuma_ports::VonHand).await?];
        wege.extend(crate::befehle::wege_der(ctx, MELDUNGSART).await?);
        let begun = crate::eric::begun_by_hand(ctx, &s.meldung, s.f.version).await?;
        Ok(ausgeben(s, wege, begun, ctx.sprache))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "ZmFreigebenPayload")]
pub struct FreigebenPayload {
    pub meldung: String,
    /// `stand_hash` of the Meldung the person saw.
    pub hash: String,
    /// "Ich habe die Zeilen geprüft".
    #[serde(rename = "checked")]
    pub geprueft: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmFreigegeben")]
pub struct Freigegeben {
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    pub meldung: String,
    pub version: i32,
    pub hash: String,
}

fn schon_uebermittelt() -> Error {
    conflict(
        "this version of the Zusammenfassende Meldung is already transmitted; only a Berichtigung follows",
        "Diese Version der Zusammenfassenden Meldung ist schon übermittelt; es folgt nur eine Berichtigung.",
        "A Berichtigung follows when a Buchung of the period changes a line.",
        "Eine Berichtigung folgt, wenn eine Buchung des Zeitraums eine Zeile ändert",
    )
}

pub struct Freigeben;

impl Command for Freigeben {
    const NAME: &'static str = "zusammenfassende_meldung.release";
    const ZWEITER_FAKTOR: bool = true;
    const DESCRIPTION: &'static str = "Gives the Freigabe for exactly the lines of the Zusammenfassende Meldung the person saw (its hash): a human of the Mandant only, for one Übermittlung. Refused while a turnover has no USt-IdNr. of the Kunde or the lines differ from a transmitted Voranmeldung of the quarter.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    const HUMAN_INHABER_ONLY: bool = true;
    type Payload = FreigebenPayload;
    type Output = Freigegeben;
    async fn handle(p: FreigebenPayload, ctx: &mut Ctx) -> Result<Freigegeben, Error> {
        let s = stand(ctx, &p.meldung).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        if let Some((_, e)) = fehlt(&s, ctx.sprache) {
            return Err(e);
        }
        if p.hash != hex::encode(&s.hash) {
            return Err(angaben::hash_geaendert());
        }
        if !p.geprueft {
            return Err(validation(
                "confirm that you checked the lines (geprueft: true)",
                "Bestätige, dass du die Zeilen geprüft hast.",
            ));
        }
        let id = angaben::freigabe_speichern(
            ctx,
            angaben::NeueFreigabe {
                meldung: &s.meldung,
                version: s.f.version,
                hash: &s.hash,
                stand: &s.stand,
                werte: serde_json::to_value(&s.zeilen).map_err(internal)?,
                formular: FORMULAR,
                formular_ab: s.def.gueltig_ab,
                stammdaten: json!({ "ust_idnr": s.ust_idnr }),
            },
        )
        .await?;
        if let Some(f) = &s.frist
            && s.f.gesendet.is_empty()
            && f.lage != Lage::Offen
        {
            let folge = f.folge.clone().unwrap_or_default();
            ctx.warn("frist_expired", &folge, &folge);
        }
        warnen(ctx, &s);
        Ok(Freigegeben {
            freigabe_id: id,
            meldung: s.meldung,
            version: s.f.version,
            hash: p.hash,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ZmEingabeblatt {
    pub meldung: String,
    pub version: i32,
    pub hash: String,
    #[serde(rename = "release_id")]
    pub freigabe_id: Uuid,
    /// A line changed since the Freigabe: the sheet is outdated.
    #[serde(rename = "outdated")]
    pub veraltet: bool,
    /// Head of the form.
    pub ust_idnr: Option<String>,
    #[serde(rename = "period")]
    pub zeitraum: String,
    pub berichtigung: bool,
    /// One row per USt-IdNr. and kind as released, to type or copy into the portal.
    #[serde(rename = "rows")]
    pub zeilen: Vec<Meldezeile>,
}

fn blatt(s: &Stand, f: &angaben::Freigabe) -> ZmEingabeblatt {
    let m: BTreeMap<String, String> = serde_json::from_value(f.stand["meldezeilen"].clone()).unwrap_or_default();
    ZmEingabeblatt {
        meldung: s.meldung.clone(),
        version: f.version,
        hash: hex::encode(&f.hash),
        freigabe_id: f.id,
        veraltet: f.hash != s.hash,
        ust_idnr: f.stand["ust_idnr"].as_str().map(String::from),
        zeitraum: f.stand["zeitraum"].as_str().unwrap_or_default().into(),
        berichtigung: f.stand["berichtigung"].as_bool().unwrap_or(false),
        zeilen: meldezeilen_liste(&m),
    }
}

pub struct Eingabeblatt;

impl Command for Eingabeblatt {
    const NAME: &'static str = "zusammenfassende_meldung.input_sheet";
    const DESCRIPTION: &'static str = "The input sheet of the newest Freigabe of the Zusammenfassende Meldung: one row per USt-IdNr. and kind as released, to enter by hand in Mein ELSTER.";
    const KIND: Kind = Kind::Query;
    type Payload = ZmPayload;
    type Output = ZmEingabeblatt;
    async fn handle(p: ZmPayload, ctx: &mut Ctx) -> Result<ZmEingabeblatt, Error> {
        let s = stand(ctx, &p.meldung).await?;
        let f = s.f.freigabe.as_ref().ok_or_else(angaben::nicht_freigegeben)?;
        Ok(blatt(&s, f))
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmBegonnen")]
pub struct Begonnen {
    pub uebermittlung_id: Uuid,
    /// begonnen; on an electronic way angenommen, abgelehnt, unknown or test_accepted.
    pub state: String,
    pub transferticket: Option<String>,
    pub reason: Option<String>,
    /// None when only an earlier transmission was recorded.
    pub eingabeblatt: Option<ZmEingabeblatt>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZmTransmitPayload {
    pub meldung: String,
    /// The way; von_hand when absent.
    #[serde(default)]
    pub weg: Option<String>,
    /// A person confirms that she did not file it by hand, after the input sheet was opened.
    #[serde(default)]
    pub not_filed_by_hand: bool,
}

pub struct Uebermitteln;

impl Command for Uebermitteln {
    const NAME: &'static str = "zusammenfassende_meldung.transmit";
    const DESCRIPTION: &'static str = "Starts the Übermittlung of the Zusammenfassende Meldung, by hand in Mein ELSTER unless another way of the installation is chosen: returns the input sheet of the valid Freigabe; the Übermittlung waits for the Transferticket.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = ZmTransmitPayload;
    type Output = Begonnen;
    async fn handle(p: ZmTransmitPayload, ctx: &mut Ctx) -> Result<Begonnen, Error> {
        // First, from the stored Freigabe: the Meldung may no longer exist as it was sent.
        if let Some(done) = crate::eric::settle(ctx, MELDUNGSART, &p.meldung).await? {
            return Ok(Begonnen {
                uebermittlung_id: done.id,
                state: done.state.into(),
                transferticket: done.transferticket,
                reason: done.reason,
                eingabeblatt: None,
            });
        }
        let s = stand(ctx, &p.meldung).await?;
        crate::eric::nothing_open(ctx, MELDUNGSART, &s.meldung, s.p.von, s.p.bis, None).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        let f = s.f.gueltige(&s.hash).ok_or_else(angaben::keine_gueltige)?;
        // What holds for the Freigabe holds for the Übermittlung: it need not change a line.
        if let Some((_, e)) = fehlt(&s, ctx.sprache) {
            return Err(e);
        }
        let b = blatt(&s, f);
        let weg = p.weg.as_deref().unwrap_or("von_hand");
        if weg != "von_hand" {
            let weg = crate::befehle::wege(ctx)
                .into_iter()
                .find(|w| w.name() == weg && w.meldungsarten().contains(&MELDUNGSART))
                .ok_or_else(|| {
                    validation(
                        format!("no way {weg} for this Meldung; this installation offers von_hand"),
                        format!("Den Weg {weg} gibt es für diese Meldung nicht; angeboten wird von_hand."),
                    )
                })?;
            let mode = weg
                .electronic()
                .ok_or_else(|| validation("this way sends no data set", "Dieser Weg sendet keinen Datensatz."))?;
            crate::elster::declarant_fits(&f.stand, true)?;
            let datensatz = crate::elster::zm(&f.stand, mode).map_err(crate::eric::no_data_set)?;
            let released_by: serde_json::Value = sqlx::query_scalar("select actor from meldung_freigabe where id = $1")
                .bind(f.id)
                .fetch_one(ctx.db())
                .await?;
            let done = crate::eric::transmit(
                ctx,
                weg,
                crate::eric::Job {
                    meldung: s.meldung.clone(),
                    meldungsart: MELDUNGSART,
                    von: s.p.von,
                    bis: s.p.bis,
                    version: f.version,
                    freigabe_id: f.id,
                    released_by,
                    hash: f.hash.clone(),
                    stand: f.stand.clone(),
                    stammdaten: f.stammdaten.clone(),
                    eingabeblatt: serde_json::to_value(&b).map_err(internal)?,
                    datensatz,
                    not_filed_by_hand: p.not_filed_by_hand,
                },
            )
            .await?;
            return Ok(Begonnen {
                uebermittlung_id: done.id,
                state: done.state.into(),
                transferticket: done.transferticket,
                reason: done.reason,
                eingabeblatt: Some(b),
            });
        }
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &s.meldung,
                meldungsart: MELDUNGSART,
                von: s.p.von,
                bis: s.p.bis,
                version: s.f.version,
                freigabe_id: Some(f.id),
                weg: "von_hand",
                hash: &s.hash,
                stand: &s.stand,
                stammdaten: &f.stammdaten,
                protokoll: Some(serde_json::to_value(&b).map_err(internal)?),
            },
        )
        .await?;
        Ok(Begonnen {
            uebermittlung_id: id,
            state: "begonnen".into(),
            transferticket: None,
            reason: None,
            eingabeblatt: Some(b),
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "ZmVermerkenPayload")]
pub struct VermerkenPayload {
    pub meldung: String,
    pub transferticket: String,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmVermerkt")]
pub struct Vermerkt {
    pub uebermittlung_id: Uuid,
    pub version: i32,
    pub transferticket: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
}

pub struct Vermerken;

impl Command for Vermerken {
    const NAME: &'static str = "zusammenfassende_meldung.mark_as_transmitted";
    const DESCRIPTION: &'static str = "Records the Transferticket of the Zusammenfassende Meldung typed into Mein ELSTER: the version is transmitted, its Freigabe used up and the period locked. Refused when a line changed since the Freigabe.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = VermerkenPayload;
    type Output = Vermerkt;
    async fn handle(p: VermerkenPayload, ctx: &mut Ctx) -> Result<Vermerkt, Error> {
        let ticket = angaben::transferticket(&p.transferticket)?;
        let s = stand(ctx, &p.meldung).await?;
        if s.f.bereits_uebermittelt() {
            return Err(schon_uebermittelt());
        }
        crate::eric::nothing_open(ctx, MELDUNGSART, &s.meldung, s.p.von, s.p.bis, None).await?;
        let f = s.f.freigabe.as_ref().ok_or_else(angaben::nicht_freigegeben)?;
        if s.f.gueltige(&s.hash).is_none() {
            return Err(angaben::verfallen());
        }
        let u = angaben::begonnene(ctx, f.id)
            .await?
            .ok_or_else(angaben::nicht_begonnen)?;
        let heute = ctx.heute();
        angaben::angenommen(ctx, u, &s.meldung, s.f.version, &ticket, heute).await?;
        Ok(Vermerkt {
            uebermittlung_id: u,
            version: s.f.version,
            transferticket: ticket,
            uebermittelt_am: heute,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "ZmExternZeile")]
pub struct ExternZeile {
    pub ust_idnr: String,
    /// L, S or D.
    #[serde(rename = "kind")]
    pub art: String,
    /// Full euros, as transmitted.
    #[serde(rename = "amount")]
    pub betrag: i64,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "ZmExternPayload")]
pub struct ExternPayload {
    pub meldung: String,
    #[serde(rename = "transmitted_on")]
    pub uebermittelt_am: NaiveDate,
    pub transferticket: String,
    /// Every line as transmitted.
    #[serde(rename = "rows")]
    pub zeilen: Vec<ExternZeile>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmAbweichung")]
pub struct Abweichung {
    pub ust_idnr: String,
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(rename = "transmitted")]
    pub uebermittelt: Option<String>,
    pub berechnet: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "ZmExtern")]
pub struct Extern {
    pub meldung: String,
    pub version: i32,
    pub uebermittlung_id: Uuid,
    /// The lines whose transmitted amount differs from the computed one.
    #[serde(rename = "deviations")]
    pub abweichungen: Vec<Abweichung>,
}

pub struct ExternErfassen;

impl Command for ExternErfassen {
    const NAME: &'static str = "zusammenfassende_meldung.record_external";
    const DESCRIPTION: &'static str = "Records a Zusammenfassende Meldung filed outside the product (extern abgegeben): date, Transferticket and the transmitted lines. The lines are a record and never used as computed values; a difference returns the warning extern_weicht_ab.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Filing);
    type Payload = ExternPayload;
    type Output = Extern;
    async fn handle(p: ExternPayload, ctx: &mut Ctx) -> Result<Extern, Error> {
        let ticket = angaben::transferticket(&p.transferticket)?;
        if p.uebermittelt_am > ctx.heute() {
            return Err(validation(
                format!("uebermittelt_am {} lies in the future", p.uebermittelt_am),
                format!(
                    "Das Übermittlungsdatum {} liegt in der Zukunft.",
                    Sprache::De.tag(p.uebermittelt_am)
                ),
            ));
        }
        let mut s = stand(ctx, &p.meldung).await?;
        // A version sent after the backup this database was restored from.
        match crate::eric::nothing_open(ctx, MELDUNGSART, &s.meldung, s.p.von, s.p.bis, Some(&ticket)).await? {
            Some(version) => s.f.version = version,
            None if s.f.bereits_uebermittelt() => return Err(schon_uebermittelt()),
            None => {}
        }
        let mut werte = BTreeMap::new();
        for z in &p.zeilen {
            let u = ustid(Some(&z.ust_idnr)).ok_or_else(|| validation("ust_idnr is empty", "Die USt-IdNr. fehlt."))?;
            if s.def.art(&z.art).is_none() {
                return Err(validation(
                    format!("art {} is not a kind of the Zusammenfassende Meldung (L, S, D)", z.art),
                    format!(
                        "Art {} gibt es in der Zusammenfassenden Meldung nicht (L, S, D).",
                        z.art
                    ),
                ));
            }
            werte.insert(schluessel(&u, &z.art), z.betrag.to_string());
        }
        let mut stand_ext = s.stand.clone();
        stand_ext["werte"] = json!(werte);
        stand_ext["meldezeilen"] = json!(werte);
        let h = crate::hash(&stand_ext);
        let stammdaten = json!({ "ust_idnr": s.ust_idnr });
        let id = angaben::uebermittlung_beginnen(
            ctx,
            angaben::Beginn {
                meldung: &s.meldung,
                meldungsart: MELDUNGSART,
                von: s.p.von,
                bis: s.p.bis,
                version: s.f.version,
                freigabe_id: None,
                weg: "extern",
                hash: &h,
                stand: &stand_ext,
                stammdaten: &stammdaten,
                protokoll: None,
            },
        )
        .await?;
        angaben::angenommen(ctx, id, &s.meldung, s.f.version, &ticket, p.uebermittelt_am).await?;
        let abweichungen: Vec<Abweichung> = angaben::abweichungen(&json!(werte), &json!(s.werte))
            .into_iter()
            .map(|(k, uebermittelt, berechnet)| {
                let (u, a) = k.rsplit_once(':').unwrap_or((&k, ""));
                Abweichung {
                    ust_idnr: u.into(),
                    art: a.into(),
                    uebermittelt,
                    berechnet,
                }
            })
            .collect();
        if !abweichungen.is_empty() {
            let n = abweichungen
                .iter()
                .map(|a| format!("{} ({})", a.ust_idnr, a.art))
                .collect::<Vec<_>>()
                .join(", ");
            ctx.warn(
                "external_differs",
                &format!("The transmitted lines differ from the Buchungen: {n}; check whether a Berichtigung is due."),
                &format!(
                    "Die übermittelten Zeilen weichen von den Buchungen ab: {n}. Prüfe, ob eine Berichtigung nötig ist."
                ),
            );
        }
        Ok(Extern {
            meldung: s.meldung,
            version: s.f.version,
            uebermittlung_id: id,
            abweichungen,
        })
    }
}

// ---------- upload file ----------

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "UploadDatei")]
pub struct UploadDatei {
    pub name: String,
    #[serde(rename = "content")]
    pub inhalt: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Upload {
    /// More than one when the Meldung has more lines than one file takes (warning `datei_aufgeteilt`).
    #[serde(rename = "files")]
    pub dateien: Vec<UploadDatei>,
}

/// The upload file of a released Meldungsstand for the portal's form: the one place a writer of a
/// portal format plugs in (D-266: one function, a golden file, the oracle). A form year without a
/// confirmed layout gets no file; none is confirmed yet (kb
/// foundation/elster-datenarten-und-uebermittlungswege.md, open points), so the by-hand way stays.
pub fn upload(datei: Option<&Datei>, freigegeben: bool) -> Result<Upload, Error> {
    if !freigegeben {
        return Err(angaben::nicht_freigegeben());
    }
    match datei {
        Some(d) if d.bestaetigt => Err(internal(format!("no writer for the confirmed format {}", d.format))),
        _ => Err(conflict(
            "no upload file is offered for this form year; transfer the values by hand",
            "Für dieses Formularjahr gibt es keine Datei zum Hochladen; übertrage die Werte von Hand.",
            "Use the input sheet and enter the values in Mein ELSTER.",
            "von Hand übertragen",
        )),
    }
}

pub struct DateiLesen;

impl Command for DateiLesen {
    const NAME: &'static str = "zusammenfassende_meldung.file";
    const DESCRIPTION: &'static str = "The upload file of the released Zusammenfassende Meldung for the import into the online form of Mein ELSTER, split where one file takes fewer lines. Refused for a Meldung that is not released and for a form year without a confirmed layout.";
    const KIND: Kind = Kind::Query;
    type Payload = ZmPayload;
    type Output = Upload;
    async fn handle(p: ZmPayload, ctx: &mut Ctx) -> Result<Upload, Error> {
        let s = stand(ctx, &p.meldung).await?;
        upload(s.def.datei.as_ref(), s.f.gueltige(&s.hash).is_some())
    }
}

// ---------- for the list and the Fristen ----------

/// The Zusammenfassende Meldungen of a year that exist: a Meldezeitraum with a reportable turnover
/// or a transmitted version (none for a Kleinunternehmer, none without the rule data of the year).
async fn namen(ctx: &mut Ctx, jahr_nr: i32) -> Result<Vec<String>, Error> {
    let j = match jahr(ctx, jahr_nr).await {
        Ok(j) => j,
        Err(e) if e.code == Code::Internal => return Err(e),
        Err(_) => return Ok(vec![]),
    };
    let gesendet: Vec<String> =
        sqlx::query_scalar("select distinct meldung from uebermittlung where meldungsart = $1 and meldung like $2")
            .bind(MELDUNGSART)
            .bind(format!("zm-{jahr_nr}-%"))
            .fetch_all(ctx.db())
            .await?;
    let mit = mit_posten(&j.perioden, &j.posten);
    Ok(j.perioden
        .iter()
        .filter(|p| mit.contains(p) || gesendet.contains(&p.name()))
        .map(Periode::name)
        .collect())
}

/// The Fristen of the Zusammenfassende Meldungen of a year that are due (frist.list).
pub async fn fristen(ctx: &mut Ctx, jahr_nr: i32) -> Result<Vec<Frist>, Error> {
    let mut out = Vec::new();
    for m in namen(ctx, jahr_nr).await? {
        match stand(ctx, &m).await {
            Ok(s) => out.extend(s.frist),
            Err(e) if e.code == Code::Internal => return Err(e),
            Err(_) => {}
        }
    }
    Ok(out)
}

/// The rows of the Zusammenfassende Meldungen for `filing.list`, from `von_jahr` to the year of
/// today; a Meldezeitraum that has not begun is left out.
pub(crate) async fn liste(ctx: &mut Ctx, von_jahr: i32) -> Result<Vec<crate::befehle::Meldungszeile>, Error> {
    let heute = ctx.heute();
    let mut out = Vec::new();
    for jahr_nr in von_jahr..=heute.year() {
        for m in namen(ctx, jahr_nr).await? {
            let s = match stand(ctx, &m).await {
                Ok(s) => s,
                Err(e) if e.code == Code::Internal => return Err(e),
                Err(_) => continue,
            };
            if s.p.von > heute {
                continue;
            }
            let g = s.f.gesendet.last();
            let schritt = naechster_schritt(&s, ctx.sprache);
            out.push(crate::befehle::Meldungszeile {
                hinweise: vec![],
                bezeichnung: s.p.bezeichnung(ctx.sprache),
                jahr: s.p.von.year().to_string(),
                von: s.p.von,
                bis: s.p.bis,
                zustand: s.zustand().into(),
                version: s.f.version,
                betrag: s.summe(),
                frist: s.frist.clone(),
                transferticket: g.and_then(|g| g.transferticket.clone()),
                uebermittelt_am: g.and_then(|g| g.uebermittelt_am),
                aktion: crate::befehle::Schritt {
                    code: schritt.code,
                    text: schritt.text,
                    href: schritt.href,
                },
                meldung: s.meldung,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic USt-IdNrn., made up for the tests.
    const FR: &str = "FR00300000001"; // leakguard: allow
    const NL: &str = "NL000000001B01"; // leakguard: allow
    const NL2: &str = "NL000000001B02"; // leakguard: allow
    const AT: &str = "ATU00000001"; // leakguard: allow
    const AT_GETIPPT: &str = "AT U00000001"; // leakguard: allow
    const BE: &str = "BE0000000001"; // leakguard: allow

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn def() -> Definition {
        let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
        let v = alle.iter().find(|v| v.1 == "zm").expect("zm");
        Definition::aus_eintraegen(v.2, v.3.as_array().unwrap()).unwrap()
    }

    fn regel() -> fristen::Regel {
        let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
        let v = alle.iter().find(|v| v.1 == "zusammenfassende_meldung").expect("frist");
        fristen::Regel {
            quelle_url: String::new(),
            eintraege: serde_json::from_value(v.3.clone()).unwrap(),
        }
    }

    fn p(nr: i64, art: &str, ust: Option<&str>, tag: &str, betrag: &str) -> Posten {
        Posten {
            buchung_id: Uuid::nil(),
            nummer: nr,
            datum: d(tag),
            text: String::new(),
            meldedatum: d(tag),
            art: art.into(),
            betrag: betrag.parse().unwrap(),
            ust_idnr: ust.map(String::from),
            erstellt_am: None,
            bestaetigt: true,
        }
    }

    /// The same Steuerschlüssel feeds a kind and its Kennzahl: the Auswahl of each kind equals the
    /// Auswahl of the field of the Voranmeldung 2026 (kb "Folgen für die Software" Nr. 1, § 18b UStG).
    #[test]
    fn jede_art_waehlt_wie_ihre_kennzahl() {
        let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
        let ustva = alle.iter().find(|v| v.1 == "ustva").unwrap();
        let ustva = formular::Definition::aus_eintraegen("ustva", ustva.2, ustva.3.as_array().unwrap()).unwrap();
        for a in def().arten {
            let feld = ustva
                .felder
                .iter()
                .find(|f| f.kennzahl.as_deref() == Some(a.kennzahl.as_str()));
            let va = feld
                .map(|f| serde_json::to_value(&f.auswahl).unwrap())
                .unwrap_or(json!([]));
            assert_eq!(serde_json::to_value(&a.auswahl).unwrap(), va, "art {}", a.schluessel);
        }
    }

    /// kb "Anwendung": Q4 2026, services to a Kunde in France 12.400 and in the Netherlands 16.600;
    /// lines per USt-IdNr., sum 29.000; a credit note netted, a negative sum and zero kept; a
    /// turnover without USt-IdNr. makes no line.
    #[test]
    fn golden_zeilen_je_ustid_und_art() {
        let def = def();
        let posten = [
            p(1, "S", Some(FR), "2026-10-15", "9100.00"),
            p(2, "S", Some(FR), "2026-11-20", "2000.00"),
            p(3, "S", Some(FR), "2026-12-01", "1300.00"),
            p(4, "S", Some(NL), "2026-11-05", "3000.00"),
            p(5, "S", Some(NL), "2026-12-10", "13600.00"),
            p(6, "L", Some(AT_GETIPPT), "2026-10-01", "500.40"),
            p(7, "L", Some(AT), "2026-12-01", "-1000.00"),
            p(8, "L", Some(BE), "2026-10-02", "200.00"),
            p(9, "L", Some(BE), "2026-11-02", "-200.00"),
            p(10, "S", None, "2026-11-11", "50.00"),
        ];
        let posten: Vec<Posten> = posten
            .into_iter()
            .map(|mut x| {
                x.ust_idnr = ustid(x.ust_idnr.as_deref());
                x
            })
            .collect();
        let (z, ohne) = zeilen(&def, &posten);
        let w = werte(&z);
        assert_eq!(
            w,
            BTreeMap::from([
                (format!("{AT}:L"), "-500".to_string()),
                (format!("{BE}:L"), "0".to_string()),
                (format!("{FR}:S"), "12400".to_string()),
                (format!("{NL}:S"), "16600".to_string()),
            ])
        );
        let s: Betrag = z.iter().filter(|z| z.art == "S").map(|z| z.betrag).sum();
        assert_eq!(s, Betrag::from(29000));
        assert_eq!(ohne.iter().map(|x| x.nummer).collect::<Vec<_>>(), [10]);
    }

    /// A Berichtigung holds only the changed lines; a wrong USt-IdNr. is the zero line and the new
    /// line (BZSt, Berichtigung; kb "Folgen für die Software" Nr. 7).
    #[test]
    fn berichtigung_nur_geaenderte_zeilen() {
        let alt = BTreeMap::from([
            (format!("{FR}:S"), "12400".to_string()),
            (format!("{NL}:S"), "16600".to_string()),
        ]);
        let neu = BTreeMap::from([
            (format!("{FR}:S"), "11900".to_string()),
            (format!("{NL2}:S"), "16600".to_string()),
        ]);
        assert_eq!(
            meldezeilen(Some(&alt), &neu),
            BTreeMap::from([
                (format!("{FR}:S"), "11900".to_string()),
                (format!("{NL}:S"), "0".to_string()),
                (format!("{NL2}:S"), "16600".to_string()),
            ])
        );
        assert_eq!(meldezeilen(None, &neu), neu);
    }

    /// Quarterly below the limit; monthly in the four quarters after one over it; services of a monthly
    /// filer in the last month of the quarter; a quarter without a line has no Meldung
    /// (fristen-zm-006, -007; § 18a Abs. 1 Satz 2 and 3, Abs. 2 Satz 2 UStG).
    #[test]
    fn meldezeitraeume_nach_der_grenze() {
        let waren = BTreeMap::from([
            (d("2026-04-01"), Betrag::from(30000)),
            (d("2026-05-01"), Betrag::from(25000)),
            (d("2026-06-01"), Betrag::from(10000)),
        ]);
        let ps = perioden(2026, &waren, &regel()).unwrap();
        let k: Vec<String> = ps.iter().map(Periode::name).collect();
        assert_eq!(
            k,
            [
                "zm-2026-Q1",
                "zm-2026-05",
                "zm-2026-06",
                "zm-2026-07",
                "zm-2026-08",
                "zm-2026-09",
                "zm-2026-10",
                "zm-2026-11",
                "zm-2026-12"
            ]
        );
        let juni = ps.iter().find(|p| p.name() == "zm-2026-06").unwrap();
        assert!(juni.enthaelt(&p(1, "S", None, "2026-04-15", "1")));
        assert!(!juni.enthaelt(&p(1, "L", None, "2026-04-15", "1")));
        assert!(ps[3].monatlich_wegen_grenze && !ps[0].monatlich_wegen_grenze);
    }

    /// The upload file: refused before the Freigabe, and for a form year without a confirmed layout.
    #[test]
    fn datei_ohne_bestaetigtes_format() {
        let d = def().datei;
        assert_eq!(
            upload(d.as_ref(), false).err().unwrap().next_step_de.as_deref(),
            Some("erst freigeben")
        );
        assert_eq!(
            upload(d.as_ref(), true).err().unwrap().next_step_de.as_deref(),
            Some("von Hand übertragen")
        );
    }
}
