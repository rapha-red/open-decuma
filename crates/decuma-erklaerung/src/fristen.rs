//! The Abgabefrist of a yearly return (rule data `frist jahreserklaerung`): seven months after the
//! year (§ 149 Abs. 2 Satz 1 AO) or, with an adviser engaged, the last day of February of the
//! second following year (§ 149 Abs. 3 AO), moved past a weekend or holiday (§ 108 Abs. 3 AO).

use chrono::{Months, NaiveDate};
use decuma_buchhaltung::regeln;
use decuma_commands::{Ctx, Error};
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

/// `frist.list` of a GmbH or UG (api-run H8): the yearly returns of `jahr` with their Abgabefrist
/// (rule data `frist jahreserklaerung`): the Umsatzsteuererklärung (§ 18 Abs. 3 Satz 1 UStG; not for
/// a Kleinunternehmer without tax he declares too, § 19 Abs. 1 Satz 2, § 18 Abs. 4a UStG), the
/// Körperschaftsteuererklärung (§ 1 Abs. 1 Nr. 1 KStG) and the Gewerbesteuererklärung, also with a
/// loss (§ 14a GewStG, § 25 Abs. 1 Nr. 2 GewStDV). kb jahresabschluss/umsatzsteuererklaerung-jahr.md,
/// koerperschaftsteuer-erklaerung.md, gewerbesteuer-erklaerung.md.
pub async fn jahreserklaerungen(ctx: &mut Ctx, jahr: i32) -> Result<Vec<Frist>, Error> {
    let kapitalgesellschaft: bool = sqlx::query_scalar(
        "select mandantenart = 'juristische_person' and coalesce(rechtsform, 'gmbh') in ('gmbh', 'ug') from mandant",
    )
    .fetch_one(ctx.db())
    .await?;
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
    if !kapitalgesellschaft {
        return Ok(vec![]);
    }
    let v = Verlauf::laden(ctx).await?;
    let beraten = v.am::<bool>("berater_fuer_erklaerungen", bis).unwrap_or(false);
    let Some(tag) = roh(&r.inhalt, jahr, beraten) else {
        return Ok(vec![]);
    };
    let frist_norm = r
        .inhalt
        .iter()
        .find(|e| e["schluessel"] == if beraten { "beraten" } else { "regelfrist" })
        .and_then(|e| e["norm"].as_str())
        .unwrap_or_default()
        .to_string();
    let z = Zeitraum { von, bis };
    let kleinunternehmer = v.am::<bool>("kleinunternehmer", von) == Some(true)
        && v.am::<bool>("kleinunternehmer", bis) == Some(true)
        && !fristen::meldet_trotzdem(ctx, z).await?;
    let mut arten = vec![];
    if !kleinunternehmer {
        arten.push((decuma_meldung::JAHRESERKLAERUNG, "§ 18 Abs. 3 Satz 1 UStG"));
    }
    arten.push((crate::ertrag_befehle::KST, "§ 1 Abs. 1 Nr. 1 KStG"));
    arten.push((crate::ertrag_befehle::GEWST, "§ 14a GewStG"));
    let mut out = vec![];
    for (art, norm) in arten {
        out.push(
            fristen::feste_frist(
                ctx,
                art,
                z,
                tag,
                &format!("{norm}; {frist_norm}"),
                &r.quelle_url,
                |_| None,
            )
            .await?,
        );
    }
    Ok(out)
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
}
