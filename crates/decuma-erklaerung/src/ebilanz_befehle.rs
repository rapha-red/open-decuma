//! The E-Bilanz of a year as a Meldung (crate::jahr_meldung): the run of `ebilanz` over the
//! Sachkonten of the stored Jahresabschluss with the mapping and positions of the rule data
//! `abschluss ebilanz`, the checks against the Jahresabschluss, the Kontennachweis, and the one
//! Rückfrage of the year on the tax balance sheet.

use std::collections::{BTreeMap, BTreeSet};

use chrono::NaiveDate;
use decuma_buchhaltung::regeln;
use decuma_commands::{Code, Ctx, Error, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_meldung::tx;
use serde_json::{Value, json};

use crate::ebilanz::{self as eb, Fehler, Saldo};
use crate::ebilanz_teile::{self as teile, Anlagenspiegel, Bvv, BvvEingabe};
use crate::jahr_meldung::{Berechnung, Frage, Zeile};

use decuma_commands::conflict;

fn wartet(jahr: i32) -> Error {
    conflict(
        format!("the Jahresabschluss {jahr} is not aufgestellt yet; the E-Bilanz rests on it"),
        format!("Der Jahresabschluss {jahr} ist noch nicht aufgestellt; die E-Bilanz beruht auf ihm."),
        "Set up the Jahresabschluss in the workbook of the year (#/steuern/jahresabschluss).",
        "Jahresabschluss in der Arbeitsmappe des Jahres aufstellen",
    )
}

/// The parts of the balance-sheet Konten as the stored Bilanz placed them (kb
/// e-bilanz-kontenzuordnung-und-ergebnisverwendung.md, Regel 1: per Offener Posten, per Bankkonto,
/// the tax Konten of the year netted): Konto to (balance with Soll positive, on the Aktiva side).
pub fn bilanzseiten(werte: &Value) -> BTreeMap<String, BTreeMap<bool, Betrag>> {
    fn knoten(n: &Value, aktiv: bool, m: &mut BTreeMap<String, BTreeMap<bool, Betrag>>) {
        for k in n["konten"].as_array().into_iter().flatten() {
            let (Some(nr), Some(w)) = (
                k["konto"].as_str(),
                k["wert"].as_str().and_then(|w| w.parse::<Betrag>().ok()),
            ) else {
                continue;
            };
            *m.entry(nr.into()).or_default().entry(aktiv).or_default() += if aktiv { w } else { -w };
        }
        for c in n["kinder"].as_array().into_iter().flatten() {
            knoten(c, aktiv, m);
        }
    }
    let mut m = BTreeMap::new();
    for (seite, aktiv) in [("aktiva", true), ("passiva", false)] {
        for n in werte[seite].as_array().into_iter().flatten() {
            knoten(n, aktiv, &mut m);
        }
    }
    m
}

/// The input of the run: the Sachkonten with a balance from the Buchungen of the year up to the
/// last one the stored Jahresabschluss contains, split by Steuerschlüssel only where a mapping row
/// of the Konto is finer than the Konto; a Konto of the Bilanz in the parts and on the sides the
/// stored Bilanz shows it (`seiten`, from [`bilanzseiten`]).
pub async fn salden(
    ctx: &mut Ctx,
    betrieb: Uuid,
    jahr: i32,
    bis_nummer: i64,
    zuordnung: &[eb::Zuordnung],
    seiten: &BTreeMap<String, BTreeMap<bool, Betrag>>,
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
    let mut out = vec![];
    for ((konto, steuerschluessel), saldo) in m {
        let Some(bez) = bezeichnung(&konto) else { continue };
        match seiten.get(&konto) {
            // The Bilanz shows the same total; its parts decide the sides.
            Some(t) if t.values().copied().sum::<Betrag>() == saldo && steuerschluessel.is_none() => {
                for (aktiv, teil) in t.iter().filter(|(_, b)| !b.is_zero()) {
                    out.push(Saldo {
                        konto: konto.clone(),
                        bezeichnung: bez.clone(),
                        saldo: *teil,
                        steuerschluessel: None,
                        aktiv: Some(*aktiv),
                    });
                }
            }
            _ if !saldo.is_zero() => out.push(Saldo {
                konto,
                bezeichnung: bez,
                saldo,
                steuerschluessel,
                aktiv: None,
            }),
            _ => {}
        }
    }
    Ok(out)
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
    /// The Betriebsvermögensvergleich; None while a question is open.
    pub bvv: Option<Bvv>,
    /// The Anlagenspiegel; None while a refusal stands.
    pub anlagen: Option<Anlagenspiegel>,
    /// What only the person can say, and what blocks the Freigabe and the file until it is said.
    pub fragen: Vec<Frage>,
    /// A case this version does not support, worded neutrally.
    pub nicht_unterstuetzt: Option<Error>,
    /// The Angaben of the year (newest per line).
    pub angaben: BTreeMap<String, Value>,
    /// The German label of each position and fact of the taxonomy (rule data abschluss
    /// ebilanz_bezeichnung): what a person reads; the file keeps the identifiers.
    pub bezeichnungen: BTreeMap<String, String>,
}

impl Ergebnis {
    /// The label of a position for a person; its identifier where the rule data have none.
    pub fn bezeichnung<'a>(&'a self, name: &'a str) -> &'a str {
        self.bezeichnungen.get(name).map_or(name, String::as_str)
    }
}

pub(crate) async fn bezeichnungen(ctx: &mut Ctx, bis: NaiveDate) -> Result<BTreeMap<String, String>, Error> {
    let Ok(r) = regeln::version(ctx, "abschluss", "ebilanz_bezeichnung", bis).await else {
        return Ok(BTreeMap::new());
    };
    Ok(r.inhalt
        .iter()
        .filter_map(|x| Some((x["schluessel"].as_str()?.into(), x["bezeichnung"].as_str()?.into())))
        .collect())
}

/// The Konten of the equity (mapping rows on a position of the Eigenkapital, ranges left out).
fn eigenkapital_konten(rd: &eb::Regeldaten) -> Vec<String> {
    rd.zuordnung
        .iter()
        .filter(|z| z.haben.starts_with("bs.eqLiab.equity") && !z.konto.contains('-'))
        .map(|z| z.konto.clone())
        .collect()
}

/// Everything the Betriebsvermögensvergleich needs besides the run: the answers of the person, the
/// previous year, the distributions and the contributions of the year.
async fn bvv_rechnen(
    ctx: &mut Ctx,
    betrieb: Uuid,
    jahr: i32,
    lauf: &eb::Lauf,
    rd: &eb::Regeldaten,
    plan: &decuma_buchhaltung::journal::Plan,
    angaben: &BTreeMap<String, Value>,
) -> Result<(Option<Bvv>, Vec<Frage>), Error> {
    let sp = ctx.sprache;
    let frage = |schluessel: &str, en: &str, de: &str| Frage {
        schluessel: schluessel.into(),
        frage: tx(sp, en, de),
        norm: "§ 5b Abs. 1 EStG; § 4 Abs. 1 Satz 1 EStG".into(),
    };
    let betrag = |k: &str| {
        angaben
            .get(k)
            .and_then(Value::as_str)
            .and_then(|x| x.parse::<Betrag>().ok())
    };
    let mut fragen = vec![];
    let (von, bis) = (
        NaiveDate::from_ymd_opt(jahr, 1, 1),
        NaiveDate::from_ymd_opt(jahr, 12, 31),
    );
    let vortrag: Vec<String> = plan
        .konten
        .values()
        .filter(|k| k.art == "vortrag")
        .map(|k| k.nummer.clone())
        .collect();
    // The previous year: the person's figure (first year in Decuma, or the figure of an assessment
    // that differs), else the Eigenkapital of the stored Schlussbilanz of the year before; in the
    // year of the founding the Eigenkapital of the opening values of the year, none without them (kb
    // e-bilanz-betriebsvermoegensvergleich-und-anlagenspiegel.md, erstes Wirtschaftsjahr).
    let vorjahr = match betrag("betriebsvermoegen_vorjahr") {
        Some(b) => Some(b),
        None => {
            let w: Option<Value> = sqlx::query_scalar(
                "select werte from jahresabschluss where betrieb_id = $1 and jahr = $2 order by version desc limit 1",
            )
            .bind(betrieb)
            .bind(jahr - 1)
            .fetch_optional(ctx.db())
            .await?;
            let beginn: Option<NaiveDate> = sqlx::query_scalar("select taetigkeit_beginn from betrieb where id = $1")
                .bind(betrieb)
                .fetch_one(ctx.db())
                .await?;
            let gegruendet = beginn.is_some_and(|b| Some(b) >= von && Some(b) <= bis);
            match w.and_then(|w| {
                w["passiva"].as_array()?.iter().find(|n| n["position"] == "passiva.A")?["wert"]
                    .as_str()?
                    .parse::<Betrag>()
                    .ok()
            }) {
                Some(b) => Some(b),
                None if gegruendet => Some(
                    sqlx::query_scalar(
                        "select coalesce(sum(case when l.seite = 'haben' then l.betrag else -l.betrag end), 0)
                           from buchungszeile l join buchung b on b.id = l.buchung_id
                          where b.betrieb_id = $1 and b.datum between $2 and $3 and l.konto = any($4)
                            and exists (select 1 from buchungszeile v where v.buchung_id = b.id and v.konto = any($5))",
                    )
                    .bind(betrieb)
                    .bind(von)
                    .bind(bis)
                    .bind(eigenkapital_konten(rd))
                    .bind(&vortrag)
                    .fetch_one(ctx.db())
                    .await?,
                ),
                None => None,
            }
        }
    };
    if vorjahr.is_none() {
        fragen.push(frage(
            "betriebsvermoegen_vorjahr",
            "What is the tax Betriebsvermögen at the end of the previous year, as transmitted for it (after an amended assessment: the one the assessment rests on)?",
            "Wie hoch ist das steuerliche Betriebsvermögen am Ende des Vorjahrs, so wie es für das Vorjahr übermittelt wurde (nach einer geänderten Veranlagung: das der Festsetzung zugrunde gelegte)?",
        ));
    }
    let anpassung = betrag("kapitalanpassung");
    if anpassung.is_none() {
        fragen.push(frage(
            "kapitalanpassung",
            "Is there a Kapitalanpassung for the year, for example after a tax audit? State the amount, or 0.00 for none.",
            "Gibt es für das Jahr eine Kapitalanpassung, zum Beispiel nach einer Betriebsprüfung? Gib den Betrag an, oder 0,00 für keine.",
        ));
    }
    // Hidden distributions and contributions: the Betriebsvermögensvergleich follows the books (a
    // vGA booked as an expense and a hidden contribution booked as income stay in the result, one
    // booked into the capital reserve is a contribution); whether there is one is a question of the
    // Körperschaftsteuer, not of the E-Bilanz (kb, Woher jeder Wert kommt).
    // Open distributions resolved in the year, from the posted Gewinnausschüttungen.
    let rows: Vec<Value> = sqlx::query_scalar("select angaben from ausschuettung where beschluss_am between $1 and $2")
        .bind(von)
        .bind(bis)
        .fetch_all(ctx.db())
        .await?;
    let ausschuettung: Betrag = rows
        .iter()
        .filter_map(|a| a["betrag"].as_str()?.parse::<Betrag>().ok())
        .sum();
    // Contributions: credits of the year on the Konten of the subscribed capital and the capital
    // reserve, except the Buchungen against a Vortragskonto (opening values).
    let konten: Vec<&str> = rd
        .zuordnung
        .iter()
        .filter(|z| {
            z.haben.starts_with("bs.eqLiab.equity.subscribed") || z.haben.starts_with("bs.eqLiab.equity.capRes")
        })
        .map(|z| z.konto.as_str())
        .collect();
    let einlage: Betrag = sqlx::query_scalar(
        "select coalesce(sum(case when l.seite = 'haben' then l.betrag else -l.betrag end), 0)
           from buchungszeile l join buchung b on b.id = l.buchung_id
          where b.betrieb_id = $1 and b.datum between $2 and $3 and l.konto = any($4)
            and not exists (select 1 from buchungszeile v where v.buchung_id = b.id and v.konto = any($5))",
    )
    .bind(betrieb)
    .bind(von)
    .bind(bis)
    .bind(&konten)
    .bind(&vortrag)
    .fetch_one(ctx.db())
    .await?;
    let w = |k: &str| lauf.werte.get(k).copied().unwrap_or_default();
    let (Some(vorjahr), Some(anpassung)) = (vorjahr, anpassung) else {
        return Ok((None, fragen));
    };
    match teile::bvv(&BvvEingabe {
        ende: w("bs.eqLiab.equity") - w("bs.ass.deficitNotCoveredByCapital"),
        jahresueberschuss: w("is.netIncome"),
        vorjahr,
        kapitalanpassung: anpassung,
        ausschuettung,
        einlage: einlage.max(Betrag::ZERO),
    }) {
        Ok(b) => Ok((Some(b), fragen)),
        Err(d) => {
            let d = d.abs();
            fragen.push(frage(
                "eigenkapitalbewegung",
                &format!("The Betriebsvermögen at the end differs by {d} from what the previous year, the distributions, the contributions and the Kapitalanpassung give with the result; a movement of the equity is not classified. Check the figure of the previous year and the Kapitalanpassung."),
                &format!("Das Betriebsvermögen am Ende weicht um {} von dem ab, was Vorjahr, Ausschüttungen, Einlagen und Kapitalanpassung mit dem Ergebnis ergeben; eine Bewegung des Eigenkapitals ist nicht eingeordnet. Prüfe den Wert des Vorjahrs und die Kapitalanpassung.", Sprache::De.eur(d)),
            ));
            Ok((None, fragen))
        }
    }
}

/// The refusal of a run of the E-Bilanz that does not balance or maps no position.
pub fn lauf_fehler(f: Fehler) -> Error {
    match f {
        Fehler::OhneZuordnung(k) => conflict(
            format!(
                "the Konten {} have a balance but no position of the taxonomy",
                k.join(", ")
            ),
            format!(
                "Die Konten {} haben einen Saldo, aber keine Position der Taxonomie.",
                k.join(", ")
            ),
            "Konto zuordnen",
            "Konto zuordnen",
        ),
        Fehler::SteuerlichUnzulaessig(k) => conflict(
            format!(
                "the Konten {} have a balance on a Posten that is not permitted in the tax balance sheet; a tax balance sheet that differs from the commercial one is not supported",
                k.join(", ")
            ),
            format!(
                "Die Konten {} haben einen Saldo auf einem Posten, der in der Steuerbilanz nicht zulässig ist; eine Steuerbilanz, die von der Handelsbilanz abweicht, unterstützt Decuma nicht.",
                k.join(", ")
            ),
            "Hand in the E-Bilanz with another program and record it as filed elsewhere.",
            "E-Bilanz mit einem anderen Programm abgeben und als extern abgegeben vermerken",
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
        Fehler::VortragNebenBilanzgewinn(v) => conflict(
            format!(
                "the Bilanz shows a Bilanzgewinn, but the Gewinn- or Verlustvortrag still carries {v}; no E-Bilanz is made"
            ),
            format!(
                "Die Bilanz zeigt einen Bilanzgewinn, aber der Gewinn- oder Verlustvortrag hat noch einen Saldo von {}; die E-Bilanz wird nicht erstellt.",
                decuma_commands::Sprache::De.eur(v)
            ),
            "Post the closing entry that rebooks the Vortrag (UG) in the Jahresabschluss.",
            "Abschlussbuchung „Umbuchung des Gewinn- und Verlustvortrags“ im Jahresabschluss buchen",
        ),
    }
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
    let namen = bezeichnungen(ctx, bis).await?;
    let seiten = bilanzseiten(&werte);
    let sa = salden(ctx, betrieb, jahr, nr, &rd.zuordnung, &seiten, |k| {
        plan.konten.get(k).map(|x| x.bezeichnung.clone())
    })
    .await?;
    let lauf = eb::lauf(&sa, &rd.zuordnung, &rd.positionen, rd.vorzeichen).map_err(lauf_fehler)?;
    let b = |k: &str| {
        werte[k]
            .as_str()
            .and_then(|x| x.parse::<Betrag>().ok())
            .unwrap_or_default()
    };
    let angaben = crate::jahr_meldung::angaben_lesen(ctx, crate::jahr_meldung::EBILANZ, jahr).await?;
    let mut nicht_unterstuetzt = None;
    let (bvv, fragen) = bvv_rechnen(ctx, betrieb, jahr, &lauf, &rd, &plan, &angaben).await?;
    // The Anlagenspiegel from the Anlagenverzeichnis, by the mapping of the Bilanz; it must tie to it.
    let j = decuma_abschluss::befehle::jahr_laden(ctx, jahr, false).await?;
    let gwg_abgang = decuma_abschluss::befehle::gwg_als_abgang(ctx, bis).await?;
    let alle: Vec<_> = decuma_abschluss::befehle::anlagen(ctx, betrieb)
        .await?
        .into_iter()
        .map(|a| a.anlage)
        .collect();
    let anlagen = match teile::anlagen_zeilen(
        &alle,
        |k| rd.zuordnung.iter().find(|z| z.konto == k).map(|z| z.soll.clone()),
        jahr,
        &j.r,
        j.wj_monat,
        j.grenzen.rundung,
        gwg_abgang,
    ) {
        Ok(z) => {
            let sp = teile::anlagenspiegel(&z, &rd.positionen, rd.sofortart);
            match teile::abgleich(&sp, &lauf.werte).first() {
                None => Some(sp),
                Some((p, all, bil)) => {
                    nicht_unterstuetzt.get_or_insert_with(|| {
                        conflict(
                            format!("the Anlagenverzeichnis does not tie to the Bilanz: {p} shows {all} against {bil}; no E-Bilanz is made"),
                            format!(
                                "Das Anlagenverzeichnis stimmt nicht mit der Bilanz überein: „{}“ zeigt {} gegen {} in der Bilanz; die E-Bilanz wird nicht erstellt.",
                                namen.get(p.as_str()).unwrap_or(p),
                                Sprache::De.eur(*all),
                                Sprache::De.eur(*bil)
                            ),
                            "Check the Anlagenverzeichnis: every purchase on a Konto of the fixed assets needs its entry.",
                            "Anlagenverzeichnis prüfen: Jeder Kauf auf einem Anlagekonto braucht seinen Eintrag.",
                        )
                    });
                    None
                }
            }
        }
        Err(konten) => {
            nicht_unterstuetzt.get_or_insert_with(|| {
                conflict(
                    format!(
                        "the Konten {} of the fixed assets have no position of the taxonomy",
                        konten.join(", ")
                    ),
                    format!(
                        "Die Anlagekonten {} haben keine Position der Taxonomie.",
                        konten.join(", ")
                    ),
                    "Konto zuordnen",
                    "Konto zuordnen",
                )
            });
            None
        }
    };
    Ok(Some(Ergebnis {
        lauf,
        positionen: rd.positionen,
        taxonomie,
        zulaessig,
        bilanzsumme: b("bilanzsumme"),
        jahresergebnis: b("jahresergebnis"),
        bvv,
        anlagen,
        fragen,
        nicht_unterstuetzt,
        angaben,
        bezeichnungen: namen,
    }))
}

pub async fn als_meldung(ctx: &mut Ctx, jahr: i32) -> Result<Berechnung, Error> {
    let sp = ctx.sprache;
    let Some(mut e) = rechnen(ctx, jahr).await? else {
        return Ok(Berechnung::leer(wartet(jahr)));
    };
    let mut b = Berechnung::leer(wartet(jahr));
    b.wartet = None;
    let w = |k: &str| e.lauf.werte.get(k).copied().unwrap_or_default();
    let pruefungen = vec![
        json!({ "pruefung": "aktiva_gleich_passiva", "ok": w("bs.ass") == w("bs.eqLiab") }),
        if e.lauf.bilanzgewinn {
            json!({ "pruefung": "ergebnis_guv_gleich_bilanz", "ok": w("is.netIncome") == w("incomeUse.gainLoss.netIncome")
                && w(eb::EV_BILANZGEWINN) == w(eb::BILANZGEWINN) })
        } else {
            json!({ "pruefung": "ergebnis_guv_gleich_bilanz", "ok": w("is.netIncome") == w("bs.eqLiab.equity.netIncome") })
        },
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
            formularzeile: None,
            formular: vec![],
            bezeichnung: e.bezeichnung(&p.name).into(),
            herkunft: if p.eltern.is_none() || e.positionen.iter().any(|c| c.eltern.as_ref() == Some(&p.name)) {
                "rechenschritt".into()
            } else {
                "berechnet".into()
            },
            wert: v,
        });
    }
    // The Betriebsvermögensvergleich in the order of the taxonomy; the Kapitalanpassung and the
    // figure of the previous year come from the person, the rest from the books.
    if let Some(v) = &e.bvv {
        for (n, w) in v.fakten() {
            b.zeilen.push(Zeile {
                schluessel: n.into(),
                nr: None,
                formularzeile: None,
                formular: vec![],
                bezeichnung: e.bezeichnung(n).into(),
                herkunft: if n.ends_with("capAdjustments") {
                    "angabe"
                } else {
                    "berechnet"
                }
                .into(),
                wert: w,
            });
        }
    }
    let angaben = &e.angaben;
    // A gain from the conversion of a foreign-currency balance at the Stichtag (§ 256a Satz 2 HGB)
    // makes the tax balance sheet differ (kb waehrungsumrechnung.md, Regel Nr. 7): as answered yes.
    let waehrung_gewinn: bool = sqlx::query_scalar(
        "select exists(select 1 from abschlussbuchung a, jsonb_array_elements(a.zeilen) z
          where a.jahr = $1 and a.schluessel like 'waehrung\\_%' and z->>'seite' = 'haben' and z->>'konto' in ('4840', '2660')
            and not exists (select 1 from abschlussbuchung x where x.ersetzt = a.id))",
    )
    .bind(jahr)
    .fetch_one(ctx.db())
    .await?;
    let abweichend = angaben
        .get("steuerbilanz_abweichend")
        .and_then(Value::as_bool)
        .map(|x| x || waehrung_gewinn)
        .or(waehrung_gewinn.then_some(true));
    match abweichend {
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
    b.rueckfragen.extend(e.fragen.iter().cloned());
    if b.nicht_unterstuetzt.is_none() {
        b.nicht_unterstuetzt = e.nicht_unterstuetzt.take();
    }
    if !e.lauf.auffang_konten.is_empty() {
        let k = e.lauf.auffang_konten.join(", ");
        let pr = (e.lauf.auffang_anteil * Betrag::ONE_HUNDRED).round_dp(2).normalize();
        let pr_de = pr.to_string().replace('.', ",");
        b.warnungen.push((
            "auffangposition_genutzt",
            format!("Catch-all positions carry {pr} percent of the amounts (Konten {k})."),
            format!("Auffangpositionen tragen {pr_de} Prozent der Beträge (Konten {k})."),
        ));
    }
    b.zusatz = json!({ "taxonomie": e.taxonomie, "kontennachweis": e.lauf.kontennachweis });
    b.bericht = json!({
        "taxonomie": { "vorschlag": e.taxonomie, "zulaessig": e.zulaessig },
        "kontennachweis": e.lauf.kontennachweis,
        "kontennachweis_hinweis": tx(sp, "These labels of your Konten reach the Finanzamt.", "Diese Bezeichnungen deiner Konten erreichen das Finanzamt."),
        "nil": e.lauf.nil,
        "betriebsvermoegensvergleich": e.bvv,
        "anlagenspiegel": e.anlagen,
        "auffang_konten": e.lauf.auffang_konten,
        "auffang_anteil": e.lauf.auffang_anteil,
        "pruefungen": pruefungen,
    });
    Ok(b)
}

/// The master data of the GCD module: name, address, legal form (GmbH or UG) and the Steuernummer
/// in its 13-digit ELSTER form as of `tag`; a missing piece is refused with the next step.
pub struct MandantDaten {
    name: String,
    strasse: String,
    plz: String,
    ort: String,
    nummer: String,
    rechtsform: &'static str,
    w_idnr: Option<String>,
    art_des_unternehmens: Option<String>,
    vorjahr: Option<(NaiveDate, NaiveDate)>,
}

impl MandantDaten {
    pub fn stammdaten(&self) -> crate::ebilanz_xbrl::Stammdaten<'_> {
        crate::ebilanz_xbrl::Stammdaten {
            name: &self.name,
            strasse: &self.strasse,
            plz: &self.plz,
            ort: &self.ort,
            steuernummer: &self.nummer,
            rechtsform: self.rechtsform,
            w_idnr: self.w_idnr.as_deref(),
            art_des_unternehmens: self.art_des_unternehmens.as_deref(),
            vorjahr: self.vorjahr,
        }
    }
}

/// `eroeffnung`: an Eröffnungsbilanz. Without a Steuernummer its file is not made (the Leitfaden
/// fixes no entity identifier for the Bundesfinanzamtsnummer); the next step is to transmit it once
/// the Steuernummer has arrived, which costs no Frist (kb jahresabschluss/e-bilanz-xbrl-instanz.md,
/// "Eröffnungsbilanz", ja-ebilanz-040).
/// The Wirtschaftsjahr before the calendar year `year` (kb jahresabschluss/e-bilanz-xbrl-instanz.md, "Woher diese drei
/// Stammdaten kommen"; ja-ebilanz-056): a recorded one; a Buchung before it, the whole calendar year; else from the day
/// of its Eröffnungsbilanz, else from the day the business began; none without one of them.
pub fn previous_year(
    year: i32,
    recorded: Option<(NaiveDate, NaiveDate)>,
    first_booking: Option<NaiveDate>,
    opened: Option<NaiveDate>,
    begun: Option<NaiveDate>,
) -> Option<(NaiveDate, NaiveDate)> {
    let vor = |m, d| NaiveDate::from_ymd_opt(year - 1, m, d).expect("date");
    recorded.or_else(|| {
        first_booking
            .filter(|g| *g < vor(1, 1))
            .or(opened)
            .or(begun)
            .filter(|b| *b <= vor(12, 31))
            .map(|b| (b.max(vor(1, 1)), vor(12, 31)))
    })
}

pub async fn mandant_daten(ctx: &mut Ctx, ende: NaiveDate, eroeffnung: bool) -> Result<MandantDaten, Error> {
    type Mandant = (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let (name, strasse, plz, ort, steuernummer, rechtsform): Mandant =
        sqlx::query_as("select anzeigename, strasse, plz, ort, steuernummer, rechtsform from mandant")
            .fetch_one(ctx.db())
            .await?;
    let Some(rechtsform) = rechtsform.as_deref().and_then(|r| match r {
        "gmbh" => Some("GMBH"),
        "ug" => Some("UG"),
        _ => None,
    }) else {
        return Err(conflict(
            "the data file of the E-Bilanz is made for a GmbH or a UG",
            "Die Datei der E-Bilanz erstellt Decuma für eine GmbH oder eine UG.",
            "Hand in the E-Bilanz with another program and record it as filed elsewhere.",
            "E-Bilanz mit einem anderen Programm abgeben und als extern abgegeben vermerken",
        ));
    };
    // The Steuernummer in the ELSTER format from the Bescheid's way and the Land of the
    // Finanzamt (kb foundation/steuernummer-elster-format.md); a missing piece is asked.
    let stamm = |feld: &'static str| {
        sqlx::query_scalar::<_, Value>(
            "select wert from stammdaten_stand where feld = $1 and gueltig_ab <= $2 order by gueltig_ab desc limit 1",
        )
        .bind(feld)
        .bind(ende)
    };
    let land: Option<Value> = stamm("finanzamt_land").fetch_optional(ctx.db()).await?;
    let bufa: Option<Value> = stamm("bundesfinanzamtsnummer").fetch_optional(ctx.db()).await?;
    let regeln = decuma_buchhaltung::regeln::version(ctx, "verwaltung", "steuernummer", ende)
        .await
        .map_err(|_| Error::new(Code::Internal, "rule data verwaltung steuernummer"))?;
    let fa = decuma_mandant::steuernummer::finanzaemter(ctx).await?;
    if eroeffnung && steuernummer.as_deref().unwrap_or_default().trim().is_empty() {
        return Err(conflict(
            "the data file of the Eröffnungsbilanz is made once the Steuernummer is known",
            "Die Datei der E-Bilanz zur Eröffnungsbilanz entsteht, sobald die Steuernummer bekannt ist.",
            "Transmit it after receiving the Steuernummer: enter it in the master data and ask for the file again.",
            "Nach Erhalt der Steuernummer übermitteln: Steuernummer in den Stammdaten eintragen und die Datei erneut anfordern",
        ));
    }
    let nummer = match decuma_mandant::steuernummer::elster(
        steuernummer.as_deref().unwrap_or_default(),
        land.as_ref().and_then(Value::as_str),
        bufa.as_ref().and_then(Value::as_str),
        &decuma_mandant::steuernummer::regeln(&regeln.inhalt),
        &fa,
    ) {
        Ok(n) => n,
        Err(f) => {
            return Err(conflict(
                format!("the Steuernummer of the Mandant has no valid 13-digit ELSTER form yet ({f:?})"),
                f.text(),
                "Complete the master data: the Steuernummer as on the Bescheid with the Land of the Finanzamt (master_data.set_from finanzamt_land), the Bundesfinanzamtsnummer for a Bescheid without Finanzamt, or the 13-digit number.",
                "Stammdaten vervollständigen: Steuernummer wie auf dem Bescheid mit dem Bundesland des Finanzamts, bei einem Bescheid ohne Finanzamt die Bundesfinanzamtsnummer, oder die 13-stellige Steuernummer",
            ));
        }
    };
    let w_idnr: Option<String> = sqlx::query_scalar::<_, Option<String>>("select wirtschafts_idnr from mandant")
        .fetch_one(ctx.db())
        .await?
        .filter(|w| decuma_mandant::merkmale::w_idnr_ok(w));
    let art_des_unternehmens: Option<String> = sqlx::query_scalar::<_, Value>(
        "select wert from stammdaten_stand where feld = 'business_kind' order by gueltig_ab desc limit 1",
    )
    .fetch_optional(ctx.db())
    .await?
    .and_then(|v| v.as_str().map(str::to_string));
    let vor = |m, d| NaiveDate::from_ymd_opt(chrono::Datelike::year(&ende) - 1, m, d).expect("date");
    let (begonnen, gebucht): (Option<NaiveDate>, Option<NaiveDate>) =
        sqlx::query_as("select (select min(taetigkeit_beginn) from betrieb), (select min(datum) from buchung)")
            .fetch_one(ctx.db())
            .await?;
    let eroeffnet: Option<NaiveDate> = sqlx::query_scalar(
        "select max(b.datum) from buchung b where b.erfassung ? 'eroeffnungsbilanz' and b.storno_von is null
           and b.datum between $1 and $2 and not exists (select 1 from buchung s where s.storno_von = b.id)",
    )
    .bind(vor(1, 1))
    .bind(vor(12, 31))
    .fetch_one(ctx.db())
    .await?;
    let vorjahr =
        previous_year(chrono::Datelike::year(&ende), None, gebucht, eroeffnet, begonnen).filter(|_| !eroeffnung);
    Ok(MandantDaten {
        w_idnr,
        art_des_unternehmens,
        vorjahr,
        name,
        strasse: strasse.unwrap_or_default(),
        plz: plz.unwrap_or_default(),
        ort: ort.unwrap_or_default(),
        nummer,
        rechtsform,
    })
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EbilanzDateiPayload")]
#[serde(deny_unknown_fields)]
pub struct DateiPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
}

#[derive(serde::Serialize, schemars::JsonSchema)]
#[schemars(rename = "EbilanzDatei")]
pub struct Datei {
    /// `ebilanz-<jahr>.xml`.
    #[serde(rename = "file_name")]
    pub dateiname: String,
    /// `application/xml`.
    #[serde(rename = "media_type")]
    pub medientyp: String,
    /// The XBRL instance, UTF-8.
    #[serde(rename = "content")]
    pub inhalt: String,
}

/// The data file of the E-Bilanz (XBRL, taxonomy 6.9) for a program with the official interface:
/// the Bilanz, the GuV, the Betriebsvermögensvergleich, the Anlagenspiegel and the Kontennachweis
/// of the stored Jahresabschluss. Refused while a question is open or a case is not supported.
pub struct DateiLesen;

impl decuma_commands::Command for DateiLesen {
    const NAME: &'static str = "ebilanz.file";
    const DESCRIPTION: &'static str = "The data file of the E-Bilanz (XBRL, taxonomy 6.9) of a year for a program with the official interface, made from the stored Jahresabschluss, the Betriebsvermögensvergleich, the Anlagenspiegel and the Kontennachweis. Refused while a question of the E-Bilanz is open, a case is not supported or the master data are incomplete; then the E-Bilanz is handed in with another program and recorded with ebilanz.record_external.";
    const KIND: decuma_commands::Kind = decuma_commands::Kind::Query;
    type Payload = DateiPayload;
    type Output = Datei;
    async fn handle(p: DateiPayload, ctx: &mut Ctx) -> Result<Datei, Error> {
        let b = als_meldung(ctx, p.jahr).await?;
        if let Some(w) = b.wartet {
            return Err(w);
        }
        if let Some(n) = b.nicht_unterstuetzt {
            return Err(n);
        }
        if !b.rueckfragen.is_empty() {
            // Named by their question (in the caller's language), never by their key.
            let k: Vec<&str> = b.rueckfragen.iter().map(|f| f.frage.as_str()).collect();
            return Err(conflict(
                format!("the E-Bilanz {} has open questions: {}", p.jahr, k.join(" ")),
                format!("Für die E-Bilanz {} sind noch Fragen offen: {}", p.jahr, k.join(" ")),
                "Answer the questions with filing.set_input, then ask for the file again.",
                "Die Fragen mit filing.set_input beantworten, danach die Datei erneut anfordern",
            ));
        }
        let e = rechnen(ctx, p.jahr).await?.ok_or_else(|| wartet(p.jahr))?;
        let (Some(bvv), Some(anlagen)) = (&e.bvv, &e.anlagen) else {
            return Err(Error::new(Code::Internal, "E-Bilanz parts missing without a question"));
        };
        let (beginn, ende) = (
            NaiveDate::from_ymd_opt(p.jahr, 1, 1).expect("date"),
            NaiveDate::from_ymd_opt(p.jahr, 12, 31).expect("date"),
        );
        let m = mandant_daten(ctx, ende, false).await?;
        let i = crate::ebilanz_xbrl::Instanz {
            art: crate::ebilanz_xbrl::Bilanzart::Jahresabschluss,
            stammdaten: m.stammdaten(),
            beginn,
            ende,
            stichtag: ende,
            am: ctx.heute(),
            lauf: &e.lauf,
            positionen: &e.positionen,
            bvv,
            anlagen,
        };
        let xml = crate::ebilanz_xbrl::instanz(&i).map_err(|h| {
            conflict(
                format!("the data file of the E-Bilanz {} cannot be made yet: master data or dates are incomplete", p.jahr),
                h.join(" "),
                "Complete the master data of the Mandant (Steuernummer with 13 digits, address) and ask again after the Bilanzstichtag.",
                "Stammdaten vervollständigen (Steuernummer mit 13 Ziffern, Anschrift) und nach dem Bilanzstichtag erneut anfordern",
            )
        })?;
        // The own pre-check stands between the writer and the person: nothing it finds is handed out.
        let befunde = crate::ebilanz_xbrl::vorabpruefung(&xml);
        if !befunde.is_empty() {
            return Err(Error::new(
                Code::Internal,
                format!("E-Bilanz pre-check: {}", befunde.join("; ")),
            ));
        }
        Ok(Datei {
            dateiname: format!("ebilanz-{}.xml", p.jahr),
            medientyp: "application/xml".into(),
            inhalt: xml,
        })
    }
}

/// A person reads every position and fact of the E-Bilanz by its German label: the labels of the
/// build cover each position of the rule data and each fact of the Betriebsvermögensvergleich.
#[test]
fn every_position_has_a_label() {
    let alle = decuma_regelwerk::inhalte(&decuma_regelwerk::eingebaut());
    let von = |k: &str| alle.iter().find(|v| v.1 == k).unwrap().3.as_array().unwrap().clone();
    let namen: BTreeSet<String> = von("ebilanz_bezeichnung")
        .iter()
        .filter(|x| !x["bezeichnung"].as_str().unwrap_or_default().is_empty())
        .map(|x| x["schluessel"].as_str().unwrap().to_string())
        .collect();
    let null = Betrag::ZERO;
    let bvv = teile::bvv(&BvvEingabe {
        ende: null,
        jahresueberschuss: null,
        vorjahr: null,
        kapitalanpassung: null,
        ausschuettung: null,
        einlage: null,
    })
    .unwrap();
    let fehlt: Vec<String> = von("ebilanz")
        .iter()
        .filter(|x| x["typ"] == "position")
        .map(|x| x["schluessel"].as_str().unwrap().to_string())
        .chain(bvv.fakten().iter().map(|(n, _)| n.to_string()))
        .filter(|n| !namen.contains(n))
        .collect();
    assert!(fehlt.is_empty(), "{fehlt:?}");
}
