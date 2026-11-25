//! The E-Bilanz of a year as a Meldung (crate::jahr_meldung): the run of `ebilanz` over the
//! Sachkonten of the stored Jahresabschluss with the mapping and positions of the rule data
//! `abschluss ebilanz`, the checks against the Jahresabschluss, the Kontennachweis, and the one
//! Rückfrage of the year on the tax balance sheet.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use decuma_buchhaltung::regeln;
use decuma_commands::{Code, Ctx, Error};
use decuma_core::{Betrag, Uuid};
use decuma_meldung::tx;
use serde_json::{Value, json};

use crate::ebilanz::{self as eb, Fehler, Saldo};
use crate::jahr_meldung::{Berechnung, Frage, Zeile};

fn conflict(
    en: impl Into<String>,
    de: impl Into<String>,
    next: impl Into<String>,
    next_de: impl Into<String>,
) -> Error {
    Error::new(Code::Conflict, en).de(de).next(next).next_de(next_de)
}

fn wartet(jahr: i32) -> Error {
    conflict(
        format!("the Jahresabschluss {jahr} is not aufgestellt yet; the E-Bilanz rests on it"),
        format!("Der Jahresabschluss {jahr} ist noch nicht aufgestellt; die E-Bilanz beruht auf ihm."),
        "Set up the Jahresabschluss in the workbook of the year (#/steuern/jahresabschluss).",
        "Jahresabschluss in der Arbeitsmappe des Jahres aufstellen",
    )
}

/// The input of the run: the Sachkonten with a balance from the Buchungen of the year up to the
/// last one the stored Jahresabschluss contains, split by Steuerschlüssel only where a mapping row
/// of the Konto is finer than the Konto.
pub async fn salden(
    ctx: &mut Ctx,
    betrieb: Uuid,
    jahr: i32,
    bis_nummer: i64,
    zuordnung: &[eb::Zuordnung],
    bezeichnung: impl Fn(&str) -> Option<String>,
) -> Result<Vec<Saldo>, Error> {
    let rows: Vec<(String, Option<String>, Betrag)> = sqlx::query_as(
        "select l.konto, l.steuerschluessel, sum(case when l.seite = 'soll' then l.betrag else -l.betrag end)
           from buchungszeile l join buchung b on b.id = l.buchung_id
          where b.betrieb_id = $1 and b.datum between $2 and $3 and b.nummer <= $4
          group by l.konto, l.steuerschluessel",
    )
    .bind(betrieb)
    .bind(NaiveDate::from_ymd_opt(jahr, 1, 1))
    .bind(NaiveDate::from_ymd_opt(jahr, 12, 31))
    .bind(bis_nummer)
    .fetch_all(ctx.db())
    .await?;
    let fein: BTreeSet<&str> = zuordnung
        .iter()
        .filter(|z| z.steuerschluessel.is_some())
        .map(|z| z.konto.as_str())
        .collect();
    let mut m: BTreeMap<(String, Option<String>), Betrag> = BTreeMap::new();
    for (k, s, b) in rows {
        let s = s.filter(|_| fein.contains(k.as_str()));
        *m.entry((k, s)).or_default() += b;
    }
    Ok(m.into_iter()
        .filter(|(_, b)| !b.is_zero())
        .filter_map(|((konto, steuerschluessel), saldo)| {
            Some(Saldo {
                bezeichnung: bezeichnung(&konto)?,
                konto,
                saldo,
                steuerschluessel,
            })
        })
        .collect())
}

/// The run of the E-Bilanz for a year with what the writer needs: None while the Jahresabschluss
/// is not aufgestellt.
pub struct Ergebnis {
    pub lauf: eb::Lauf,
    pub positionen: Vec<eb::Position>,
    pub taxonomie: Option<String>,
    pub zulaessig: Vec<String>,
    pub bilanzsumme: Betrag,
    pub jahresergebnis: Betrag,
}

pub async fn rechnen(ctx: &mut Ctx, jahr: i32) -> Result<Option<Ergebnis>, Error> {
    let (von, bis) = (
        NaiveDate::from_ymd_opt(jahr, 1, 1).expect("date"),
        NaiveDate::from_ymd_opt(jahr, 12, 31).expect("date"),
    );
    let betrieb = decuma_buchhaltung::betrieb(ctx, None).await?;
    let gespeichert: Option<(i64, Value)> = sqlx::query_as(
        "select letzte_nummer, werte from jahresabschluss where betrieb_id = $1 and jahr = $2 order by version desc limit 1",
    )
    .bind(betrieb)
    .bind(jahr)
    .fetch_optional(ctx.db())
    .await?;
    let Some((nr, werte)) = gespeichert else {
        return Ok(None);
    };
    let r = regeln::version(ctx, "abschluss", "ebilanz", bis)
        .await
        .map_err(|_| decuma_abschluss::regeln::ohne_regeln(jahr, "ebilanz"))?;
    let plan = decuma_buchhaltung::journal::plan(ctx, betrieb, bis, false).await?;
    let rd = eb::regeldaten(&r.inhalt, &plan.version.kennung)
        .ok_or_else(|| Error::new(Code::Internal, "rule data abschluss ebilanz"))?;
    let (zulaessig, taxonomie) = eb::versionen(&rd.versionen, von, bis, ctx.heute());
    let sa = salden(ctx, betrieb, jahr, nr, &rd.zuordnung, |k| {
        plan.konten.get(k).map(|x| x.bezeichnung.clone())
    })
    .await?;
    let lauf = eb::lauf(&sa, &rd.zuordnung, &rd.positionen, rd.vorzeichen).map_err(|f| match f {
        Fehler::OhneZuordnung(k) => conflict(
            format!("the Konten {} have a balance but no position of the taxonomy", k.join(", ")),
            format!("Die Konten {} haben einen Saldo, aber keine Position der Taxonomie.", k.join(", ")),
            "Konto zuordnen",
            "Konto zuordnen",
        ),
        Fehler::AktivaPassiva { aktiva, passiva } => conflict(
            format!("Aktiva {aktiva} and Passiva {passiva} differ; no E-Bilanz is made"),
            format!(
                "Summe Aktiva {} und Summe Passiva {} weichen ab; die E-Bilanz wird nicht erstellt.",
                decuma_commands::Sprache::De.eur(aktiva),
                decuma_commands::Sprache::De.eur(passiva)
            ),
            "Check the Jahresabschluss and the mapping of the Konten.",
            "Jahresabschluss und Zuordnung der Konten prüfen",
        ),
        Fehler::Jahresergebnis { guv, bilanz } => conflict(
            format!("the result of the GuV {guv} and of the Bilanz {bilanz} differ; no E-Bilanz is made"),
            format!(
                "Das Jahresergebnis der GuV ({}) und der Bilanzposten ({}) stimmen nicht überein; die E-Bilanz wird nicht erstellt.",
                decuma_commands::Sprache::De.eur(guv),
                decuma_commands::Sprache::De.eur(bilanz)
            ),
            "Check the Jahresabschluss and the mapping of the Konten.",
            "Jahresabschluss und Zuordnung der Konten prüfen",
        ),
    })?;
    let b = |k: &str| {
        werte[k]
            .as_str()
            .and_then(|x| x.parse::<Betrag>().ok())
            .unwrap_or_default()
    };
    Ok(Some(Ergebnis {
        lauf,
        positionen: rd.positionen,
        taxonomie,
        zulaessig,
        bilanzsumme: b("bilanzsumme"),
        jahresergebnis: b("jahresergebnis"),
    }))
}

pub async fn als_meldung(ctx: &mut Ctx, jahr: i32) -> Result<Berechnung, Error> {
    let sp = ctx.sprache;
    let Some(e) = rechnen(ctx, jahr).await? else {
        return Ok(Berechnung::leer(wartet(jahr)));
    };
    let mut b = Berechnung::leer(wartet(jahr));
    b.wartet = None;
    let w = |k: &str| e.lauf.werte.get(k).copied().unwrap_or_default();
    let pruefungen = vec![
        json!({ "pruefung": "aktiva_gleich_passiva", "ok": w("bs.ass") == w("bs.eqLiab") }),
        json!({ "pruefung": "ergebnis_guv_gleich_bilanz", "ok": w("is.netIncome") == w("bs.eqLiab.equity.netIncome") }),
        json!({ "pruefung": "bilanzsumme_gleich_jahresabschluss", "ok": w("bs.ass") == e.bilanzsumme }),
        json!({ "pruefung": "jahresergebnis_gleich_jahresabschluss", "ok": w("is.netIncome") == e.jahresergebnis }),
    ];
    if pruefungen.iter().any(|p| p["ok"] == false) {
        b.nicht_unterstuetzt = Some(conflict(
            "the E-Bilanz differs from the stored Jahresabschluss",
            "Die E-Bilanz weicht vom gespeicherten Jahresabschluss ab.",
            "Check the mapping of the Konten.",
            "Zuordnung der Konten prüfen",
        ));
    }
    // Every position with a value or NIL, in the order of the tree as the rule data list it.
    for p in &e.positionen {
        let v = e.lauf.werte.get(&p.name).copied();
        if v.is_none() && !e.lauf.nil.contains(&p.name) {
            continue;
        }
        b.zeilen.push(Zeile {
            schluessel: p.name.clone(),
            nr: None,
            bezeichnung: p.name.clone(),
            herkunft: if p.eltern.is_none() || e.positionen.iter().any(|c| c.eltern.as_ref() == Some(&p.name)) {
                "rechenschritt".into()
            } else {
                "berechnet".into()
            },
            wert: v,
        });
    }
    let angaben = crate::jahr_meldung::angaben_lesen(ctx, crate::jahr_meldung::EBILANZ, jahr).await?;
    match angaben.get("steuerbilanz_abweichend").and_then(Value::as_bool) {
        None => b.rueckfragen.push(Frage {
            schluessel: "steuerbilanz_abweichend".into(),
            frage: tx(
                sp,
                "Do values of the tax balance sheet differ from the commercial balance sheet?",
                "Weichen Ansätze der Steuerbilanz von der Handelsbilanz ab?",
            ),
            norm: "§ 5b Abs. 1 Satz 2 EStG".into(),
        }),
        Some(true) => {
            b.nicht_unterstuetzt = Some(conflict(
                "a tax balance sheet that differs from the commercial one is not supported: the reconciliation is not built",
                "Eine Steuerbilanz, die von der Handelsbilanz abweicht, unterstützt Decuma nicht: Die Überleitungsrechnung ist nicht gebaut.",
                "Hand in the E-Bilanz with another program and record it as filed elsewhere.",
                "E-Bilanz mit einem anderen Programm abgeben und als extern abgegeben vermerken",
            ))
        }
        Some(false) => {}
    }
    if !e.lauf.auffang_konten.is_empty() {
        let k = e.lauf.auffang_konten.join(", ");
        let pr = e.lauf.auffang_anteil * Betrag::ONE_HUNDRED;
        b.warnungen.push((
            "auffangposition_genutzt",
            format!("Catch-all positions carry {pr} percent of the amounts (Konten {k})."),
            format!("Auffangpositionen tragen {pr} Prozent der Beträge (Konten {k})."),
        ));
    }
    b.zusatz = json!({ "taxonomie": e.taxonomie, "kontennachweis": e.lauf.kontennachweis });
    b.bericht = json!({
        "taxonomie": { "vorschlag": e.taxonomie, "zulaessig": e.zulaessig },
        "kontennachweis": e.lauf.kontennachweis,
        "kontennachweis_hinweis": tx(sp, "These labels of your Konten reach the Finanzamt.", "Diese Bezeichnungen deiner Konten erreichen das Finanzamt."),
        "nil": e.lauf.nil,
        "auffang_konten": e.lauf.auffang_konten,
        "auffang_anteil": e.lauf.auffang_anteil,
        "pruefungen": pruefungen,
    });
    Ok(b)
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DateiPayload {
    pub jahr: i32,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct Datei {
    pub inhalt: String,
}

/// The data file of the E-Bilanz. Not offered yet: the Betriebsvermögensvergleich and the
/// Anlagenspiegel, both required parts, are not derived, so a complete file cannot be written.
/// The writer (`ebilanz_xbrl`) runs in the case catalog and the oracle only.
pub struct DateiLesen;

impl decuma_commands::Command for DateiLesen {
    const NAME: &'static str = "ebilanz.datei";
    const DESCRIPTION: &'static str = "The data file of the E-Bilanz for a program with the official interface. Refused in this version: the file is not offered yet; the E-Bilanz is handed in with another program and recorded with ebilanz.extern_erfassen.";
    const KIND: decuma_commands::Kind = decuma_commands::Kind::Query;
    type Payload = DateiPayload;
    type Output = Datei;
    async fn handle(p: DateiPayload, _ctx: &mut Ctx) -> Result<Datei, Error> {
        Err(conflict(
            format!(
                "this version of Decuma does not offer the data file of the E-Bilanz {}",
                p.jahr
            ),
            format!(
                "Die Datei der E-Bilanz {} bietet diese Version von Decuma noch nicht an.",
                p.jahr
            ),
            "Hand in the E-Bilanz with a program that has the official interface and record it as filed elsewhere.",
            "E-Bilanz mit einem Programm mit amtlicher Schnittstelle abgeben und als extern abgegeben vermerken",
        ))
    }
}
