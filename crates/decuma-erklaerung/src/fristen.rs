//! The Abgabefrist of a yearly return (rule data `frist jahreserklaerung`): seven months after the
//! year (§ 149 Abs. 2 Satz 1 AO) or, with an adviser engaged, the last day of February of the
//! second following year (§ 149 Abs. 3 AO), moved past a weekend or holiday (§ 108 Abs. 3 AO).

use chrono::{Datelike, Months, NaiveDate};
use decuma_buchhaltung::regeln;
use decuma_commands::{Ctx, Error};
use decuma_core::Betrag;
use decuma_mandant::fristen::{self, Frist, Kalender, Land, Zeitraum};
use decuma_meldung::Verlauf;
use serde_json::Value;

/// The last day before the shift past a weekend or holiday.
fn roh(eintraege: &[Value], jahr: i32, beraten: bool) -> Option<NaiveDate> {
    let e = |s: &str, k: &str| eintraege.iter().find(|e| e["schluessel"] == s)?[k].as_u64();
    if beraten {
        let j = jahr + e("beraten", "februar_des_jahres_nach_ablauf")? as i32;
        NaiveDate::from_ymd_opt(j, 3, 1)?.pred_opt()
    } else {
        // Seven months after the end of the year: the last day of July.
        let m = e("regelfrist", "monate_nach_ablauf")? as u32;
        NaiveDate::from_ymd_opt(jahr + 1, 1, 1)?
            .checked_add_months(Months::new(m))?
            .pred_opt()
    }
}

/// A master data value recorded for the year itself (valid from its 1 January), never one of an
/// earlier year.
async fn im_jahr<T: serde::de::DeserializeOwned>(
    ctx: &mut Ctx,
    feld: &str,
    von: NaiveDate,
) -> Result<Option<T>, Error> {
    let w: Option<Value> = sqlx::query_scalar("select wert from stammdaten_stand where feld = $1 and gueltig_ab = $2")
        .bind(feld)
        .bind(von)
        .fetch_optional(ctx.db())
        .await?;
    Ok(w.and_then(|w| serde_json::from_value(w).ok()))
}

/// The facts of the Mandant for the year; None for a natürliche Person without a Betrieb.
async fn fakten(ctx: &mut Ctx, v: &Verlauf, von: NaiveDate, bis: NaiveDate) -> Result<Option<Fakten>, Error> {
    let (art, rf): (String, Option<String>) = sqlx::query_as("select mandantenart, rechtsform from mandant")
        .fetch_one(ctx.db())
        .await?;
    let betriebe: Vec<(Option<String>, Option<NaiveDate>)> =
        sqlx::query_as("select taetigkeitsart, taetigkeit_ende from betrieb")
            .fetch_all(ctx.db())
            .await?;
    let form = match (art.as_str(), rf.as_deref()) {
        ("natuerliche_person", _) if betriebe.is_empty() => return Ok(None),
        ("natuerliche_person", _) => Form::Einzelunternehmen,
        ("personengesellschaft", _) => Form::Personengesellschaft,
        (_, Some("eg")) => Form::Genossenschaft,
        (_, Some("ev")) => Form::Verein,
        _ => Form::Kapitalgesellschaft,
    };
    let art = |a: &str| betriebe.iter().any(|(x, _)| x.as_deref() == Some(a));
    let gewerblich = if art("gewerbebetrieb") {
        Some(true)
    } else if betriebe.iter().all(|(x, _)| x.is_some()) {
        Some(false)
    } else {
        None
    };
    let z = Zeitraum { von, bis };
    let kleinunternehmer = v.am::<bool>("kleinunternehmer", von) == Some(true)
        && v.am::<bool>("kleinunternehmer", bis) == Some(true)
        && !fristen::meldet_trotzdem(ctx, z).await?;
    Ok(Some(Fakten {
        form,
        gewerblich,
        freiberuflich: art("freiberuflich"),
        euer: decuma_mandant::mandant::gewinnermittlung(ctx, bis).await?
            == Some(decuma_mandant::mandant::Gewinnermittlung::Einnahmenueberschuss),
        kleinunternehmer,
        steuerbeguenstigt: v.am("steuerbeguenstigt", bis),
        wgb_einnahmen: im_jahr(ctx, "wirtschaftlicher_geschaeftsbetrieb_receipts", von).await?,
        gewerbeertrag: im_jahr(ctx, "gewerbeertrag", von).await?,
        unternehmer: if form == Form::Verein {
            v.am("unternehmer", bis)
        } else {
            Some(true)
        },
        fehlbetrag: v.am("fehlbetrag_festgestellt", von),
        requested: im_jahr(ctx, "requested_returns", von).await?.unwrap_or_default(),
        // The activity ends when its last Betrieb ends.
        taetigkeit_ende: betriebe
            .iter()
            .map(|(_, e)| *e)
            .collect::<Option<Vec<_>>>()
            .and_then(|e| e.into_iter().max()),
    }))
}

/// `frist.list`: the yearly returns of `jahr` by Rechtsform with their Abgabefrist (rule data `frist
/// jahreserklaerung`; kb fristen/jahreserklaerungen-nach-rechtsform.md). A fact the list needs and
/// that is not recorded is a warning of `frist.list` (code `annual_return_question`) naming the field, never an omission.
/// The Einkommensteuererklärung of a household with its Erklärung of the year is listed by
/// decuma-privat.
pub async fn jahreserklaerungen(ctx: &mut Ctx, jahr: i32) -> Result<Vec<Frist>, Error> {
    let (Some(von), Some(bis)) = (
        NaiveDate::from_ymd_opt(jahr, 1, 1),
        NaiveDate::from_ymd_opt(jahr, 12, 31),
    ) else {
        return Ok(vec![]);
    };
    // A year before the rule data has no such Frist.
    let Ok(r) = regeln::version(ctx, "frist", "jahreserklaerung", bis).await else {
        return Ok(vec![]);
    };
    let v = Verlauf::laden(ctx).await?;
    let Some(f) = fakten(ctx, &v, von, bis).await? else {
        return Ok(vec![]);
    };
    let Some((liste, fragen)) = erklaerungen(&f, &r.inhalt) else {
        return Ok(vec![]);
    };
    for q in fragen {
        match q {
            Frage::Verein(felder) => ctx.warn(
                "annual_return_question",
                &format!("Whether the Verein is steuerbegünstigt, the receipts of its wirtschaftliche Geschäftsbetriebe and whether it is Unternehmer decide its yearly returns; state {} with master_data.set_from.", felder.join(", ")),
                "Ob der Verein steuerbegünstigt ist, die Einnahmen seiner wirtschaftlichen Geschäftsbetriebe und ob er Unternehmer ist, entscheiden über seine Jahreserklärungen; gib diese Angaben zum Verein an.",
            ),
            Frage::Taetigkeit => ctx.warn(
                "annual_return_question",
                "Is the activity gewerblich or freiberuflich? It decides the Gewerbesteuererklärung; state taetigkeitsart with betrieb.set_activity.",
                "Ist die Tätigkeit gewerblich oder freiberuflich? Davon hängt die Gewerbesteuererklärung ab; gib die Tätigkeitsart des Betriebs an.",
            ),
        }
    }
    let beraten = v.am::<bool>("berater_fuer_erklaerungen", bis).unwrap_or(false);
    let est_privat: bool = sqlx::query_scalar("select exists(select 1 from est_erklaerung where jahr = $1)")
        .bind(jahr)
        .fetch_one(ctx.db())
        .await?;
    let mut out = vec![];
    for e in liste {
        if e.meldungsart == EINKOMMENSTEUER && est_privat {
            continue;
        }
        let Some((tag, frist_norm)) = roh_fuer(&r.inhalt, jahr, beraten, e.meldungsart, f.taetigkeit_ende) else {
            continue;
        };
        let ende = f
            .taetigkeit_ende
            .filter(|d| e.meldungsart == decuma_meldung::JAHRESERKLAERUNG && d.year() == jahr);
        let mut x = fristen::feste_frist(
            ctx,
            e.meldungsart,
            Zeitraum {
                von,
                bis: ende.unwrap_or(bis),
            },
            tag,
            &format!("{}; {frist_norm}", e.norm),
            &r.quelle_url,
            |_| None,
        )
        .await?;
        x.anlagen = e.anlagen.iter().map(|a| a.to_string()).collect();
        x.conditional = e.conditional;
        out.push(x);
    }
    Ok(out)
}

/// The kind of Mandant the yearly returns depend on (kb fristen/jahreserklaerungen-nach-rechtsform.md,
/// "Welche Erklärungen je Rechtsform").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// GmbH, UG, AG.
    Kapitalgesellschaft,
    Genossenschaft,
    Verein,
    Personengesellschaft,
    /// A natürliche Person with a Betrieb.
    Einzelunternehmen,
}

/// The facts the list of yearly returns of one Besteuerungszeitraum depends on; None: not recorded.
#[derive(Clone, Debug)]
pub struct Fakten {
    pub form: Form,
    /// Some Betrieb is a Gewerbebetrieb (Some(true)); none is and every one is known (Some(false)).
    pub gewerblich: Option<bool>,
    /// Some Betrieb is freiberuflich (Anlage S).
    pub freiberuflich: bool,
    /// The profit is determined by an Einnahmenüberschussrechnung (Anlage EÜR).
    pub euer: bool,
    /// Kleinunternehmer all year without tax he declares too (§ 19 Abs. 1, § 18 Abs. 4a UStG).
    pub kleinunternehmer: bool,
    pub steuerbeguenstigt: Option<bool>,
    /// Receipts including Umsatzsteuer of the wirtschaftliche Geschäftsbetriebe (§ 64 Abs. 3 AO).
    pub wgb_einnahmen: Option<Betrag>,
    pub gewerbeertrag: Option<Betrag>,
    /// The Verein is Unternehmer (§ 2 UStG); every other form is.
    pub unternehmer: Option<bool>,
    /// A Fehlbetrag festgestellt at the end of the year before (§ 25 Abs. 1 Nr. 6 GewStDV).
    pub fehlbetrag: Option<bool>,
    /// The activity ended on this day of the year (§ 149 Abs. 5 AO, § 16 Abs. 3 UStG).
    pub taetigkeit_ende: Option<NaiveDate>,
    /// The returns of the year the Finanzamt asked for (Meldungsarten): due whatever the limits say
    /// (§ 149 Abs. 1 Satz 2 AO, § 25 Abs. 1 Nr. 7 GewStDV).
    pub requested: Vec<String>,
}

pub const FESTSTELLUNG: &str = "feststellungserklaerung";

pub const EINKOMMENSTEUER: &str = "einkommensteuer";

/// One yearly return of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Erklaerung {
    pub meldungsart: &'static str,
    pub norm: &'static str,
    pub anlagen: Vec<&'static str>,
    /// The duty depends on a fact not recorded yet (the Gewerbeertrag of the year).
    pub conditional: bool,
}

/// A fact the list needs before it shows a return (protective default: asked, never omitted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frage {
    /// The Verein: these master data fields decide Körperschaftsteuer, Gewerbesteuer and
    /// Umsatzsteuer; no return of the Verein is listed before.
    Verein(Vec<&'static str>),
    /// Gewerbebetrieb or freiberuflich decides the Gewerbesteuer.
    Taetigkeit,
}

fn betrag(eintraege: &[Value], s: &str) -> Option<Betrag> {
    eintraege.iter().find(|e| e["schluessel"] == s)?["betrag"]
        .as_str()?
        .parse()
        .ok()
}

/// The yearly returns of one Besteuerungszeitraum and the questions still open (kb
/// fristen/jahreserklaerungen-nach-rechtsform.md); None without the limits in the rule data.
pub fn erklaerungen(f: &Fakten, eintraege: &[Value]) -> Option<(Vec<Erklaerung>, Vec<Frage>)> {
    let grenze = betrag(eintraege, "gewerbesteuer_grenze")?;
    let grenze_verein = betrag(eintraege, "gewerbesteuer_grenze_verein")?;
    let grenze_wgb = betrag(eintraege, "besteuerungsgrenze_wirtschaftlicher_geschaeftsbetrieb")?;
    let e = |meldungsart, norm| Erklaerung {
        meldungsart,
        norm,
        anlagen: vec![],
        conditional: false,
    };
    let euer = if f.euer { vec!["Anlage EÜR"] } else { vec![] };
    let mut out = vec![];
    let mut fragen = vec![];
    // The Gewerbesteuer under a limit of § 25 Abs. 1 GewStDV: listed above it or with a Fehlbetrag;
    // while the Gewerbeertrag (or the Fehlbetrag) is unknown, listed as conditional. A request of the
    // Finanzamt (Nr. 7, § 149 Abs. 1 Satz 2 AO) is applied below for every kind of return.
    let gewst = |grenze: Betrag, fehlbetrag: Option<bool>, norm| match f.gewerbeertrag {
        _ if fehlbetrag == Some(true) => Some(e(crate::ertrag_befehle::GEWST, norm)),
        Some(g) if g > grenze => Some(e(crate::ertrag_befehle::GEWST, norm)),
        Some(_) if fehlbetrag == Some(false) => None,
        _ => Some(Erklaerung {
            conditional: true,
            ..e(crate::ertrag_befehle::GEWST, norm)
        }),
    };
    match f.form {
        Form::Kapitalgesellschaft | Form::Genossenschaft => {
            out.push(e(
                crate::ertrag_befehle::KST,
                "§ 1 Abs. 1 Nr. 1 und 2, § 31 Abs. 1 KStG",
            ));
            out.push(e(
                crate::ertrag_befehle::GEWST,
                "§ 2 Abs. 2 GewStG; § 25 Abs. 1 Nr. 2 und 3 GewStDV",
            ));
        }
        Form::Verein => {
            let mut fehlt = vec![];
            if f.steuerbeguenstigt.is_none() {
                fehlt.push("steuerbeguenstigt");
            }
            if f.steuerbeguenstigt != Some(false) && f.wgb_einnahmen.is_none() {
                fehlt.push("wirtschaftlicher_geschaeftsbetrieb_receipts");
            }
            if f.unternehmer.is_none() {
                fehlt.push("unternehmer");
            }
            if !fehlt.is_empty() {
                return Some((vec![], vec![Frage::Verein(fehlt)]));
            }
            // Steuerbegünstigt: taxed only as far as a wirtschaftlicher Geschäftsbetrieb is (§ 64 Abs. 3 AO).
            let steuerpflichtig = f.steuerbeguenstigt == Some(false) || f.wgb_einnahmen.is_some_and(|x| x > grenze_wgb);
            if steuerpflichtig {
                out.push(e(
                    crate::ertrag_befehle::KST,
                    "§ 1 Abs. 1 Nr. 4, § 5 Abs. 1 Nr. 9, § 31 Abs. 1 KStG; § 64 Abs. 3 AO",
                ));
                out.extend(gewst(
                    grenze_verein,
                    Some(false),
                    "§ 2 Abs. 3, § 3 Nr. 6 GewStG; § 25 Abs. 1 Nr. 3 und 5 GewStDV",
                ));
            }
        }
        Form::Personengesellschaft | Form::Einzelunternehmen => {
            if f.form == Form::Personengesellschaft {
                out.push(Erklaerung {
                    anlagen: euer.clone(),
                    ..e(FESTSTELLUNG, "§ 180 Abs. 1 Satz 1 Nr. 2 Buchst. a, § 181 Abs. 2 AO")
                });
            } else {
                // Always listed: § 56 EStDV depends on income outside the books (protective default).
                let mut anlagen = vec![];
                if f.gewerblich == Some(true) {
                    anlagen.push("Anlage G");
                }
                if f.freiberuflich {
                    anlagen.push("Anlage S");
                }
                anlagen.extend(euer.iter().copied());
                out.push(Erklaerung {
                    anlagen,
                    ..e(EINKOMMENSTEUER, "§ 25 Abs. 3 EStG; § 56, § 60 Abs. 4 EStDV")
                });
            }
            match f.gewerblich {
                Some(true) => out.extend(gewst(
                    grenze,
                    f.fehlbetrag,
                    "§ 2 Abs. 1 GewStG; § 25 Abs. 1 Nr. 1, 6, 7 GewStDV",
                )),
                Some(false) => {}
                None => fragen.push(Frage::Taetigkeit),
            }
        }
    }
    if f.unternehmer != Some(false) && !f.kleinunternehmer {
        out.insert(0, e(decuma_meldung::JAHRESERKLAERUNG, "§ 18 Abs. 3 UStG"));
    }
    // Requested by the Finanzamt: due, whatever the limits say (kb fristen/jahreserklaerungen-nach-
    // rechtsform.md; umsatzsteuer/kleinunternehmer-19-ustg.md for the Kleinunternehmer).
    for r in &f.requested {
        let Some(art) = decuma_mandant::mandant::REQUESTABLE_RETURNS
            .iter()
            .find(|a| **a == r.as_str())
        else {
            continue;
        };
        match out.iter_mut().find(|x| x.meldungsart == *art) {
            Some(x) => x.conditional = false,
            None => out.push(e(*art, "§ 149 Abs. 1 Satz 2 AO")),
        }
    }
    Some((out, fragen))
}

/// The day a return is due before the shift, and the norm: an Umsatzsteuererklärung whose activity
/// ended in the year one month after the end (§ 149 Abs. 5 AO), else the day of `roh`.
fn roh_fuer(
    eintraege: &[Value],
    jahr: i32,
    beraten: bool,
    meldungsart: &str,
    ende: Option<NaiveDate>,
) -> Option<(NaiveDate, &'static str)> {
    if meldungsart == decuma_meldung::JAHRESERKLAERUNG
        && let Some(ende) = ende.filter(|d| d.year() == jahr)
    {
        let e = eintraege.iter().find(|e| e["schluessel"] == "taetigkeit_endet")?;
        let d = ende.checked_add_months(Months::new(e["monate_nach_ende"].as_u64()? as u32))?;
        return Some((d, "§ 149 Abs. 5 AO; § 16 Abs. 3, § 18 Abs. 3 Satz 2 UStG"));
    }
    let norm = if beraten {
        "§ 149 Abs. 3 AO"
    } else {
        "§ 149 Abs. 2 Satz 1 AO"
    };
    Some((roh(eintraege, jahr, beraten)?, norm))
}

/// The Frist of one return of the list and whether the holidays of its day are known (see `abgabe`).
pub fn termin(
    eintraege: &[Value],
    jahr: i32,
    beraten: bool,
    meldungsart: &str,
    ende: Option<NaiveDate>,
    kalender: Option<(&Kalender, Land)>,
) -> Option<(NaiveDate, bool)> {
    let (roh, _) = roh_fuer(eintraege, jahr, beraten, meldungsart, ende)?;
    let bekannt = kalender.is_some_and(|(k, _)| roh >= k.ab && roh <= k.bis);
    Some((
        fristen::verschieben(roh, kalender.filter(|_| bekannt)).0,
        bekannt || kalender.is_none(),
    ))
}

/// The Frist and whether the holidays of its year are known (outside the holiday rule data only
/// weekends move it; an internal mark, never a text).
pub fn abgabe(
    eintraege: &[Value],
    jahr: i32,
    beraten: bool,
    kalender: Option<(&Kalender, Land)>,
) -> Option<(NaiveDate, bool)> {
    let roh = roh(eintraege, jahr, beraten)?;
    let bekannt = kalender.is_some_and(|(k, _)| roh >= k.ab && roh <= k.bis);
    Some((
        fristen::verschieben(roh, kalender.filter(|_| bekannt)).0,
        bekannt || kalender.is_none(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regeln() -> Vec<Value> {
        serde_json::from_str(
            r#"[{"schluessel":"regelfrist","monate_nach_ablauf":7},{"schluessel":"beraten","februar_des_jahres_nach_ablauf":2}]"#,
        )
        .unwrap()
    }

    #[test]
    fn weekend_moves_the_frist() {
        let r = regeln();
        // 31.07.2027 is a Saturday; 28.02.2027 a Sunday (kb umsatzsteuererklaerung-jahr.md).
        assert_eq!(
            abgabe(&r, 2026, false, None).unwrap().0,
            NaiveDate::from_ymd_opt(2027, 8, 2).unwrap()
        );
        assert_eq!(
            abgabe(&r, 2025, true, None).unwrap().0,
            NaiveDate::from_ymd_opt(2027, 3, 1).unwrap()
        );
    }

    #[test]
    fn requestable_returns_are_the_kinds_of_the_list() {
        let mut a = decuma_mandant::mandant::REQUESTABLE_RETURNS.to_vec();
        let mut b = vec![
            decuma_meldung::JAHRESERKLAERUNG,
            crate::ertrag_befehle::KST,
            crate::ertrag_befehle::GEWST,
            FESTSTELLUNG,
            EINKOMMENSTEUER,
        ];
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }
}
