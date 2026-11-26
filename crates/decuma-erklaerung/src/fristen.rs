//! The Abgabefrist of a yearly return (rule data `frist jahreserklaerung`): seven months after the
//! year (§ 149 Abs. 2 Satz 1 AO) or, with an adviser engaged, the last day of February of the
//! second following year (§ 149 Abs. 3 AO), moved past a weekend or holiday (§ 108 Abs. 3 AO).

use chrono::{Months, NaiveDate};
use decuma_mandant::fristen::{self, Kalender, Land};
use serde_json::Value;

/// The Frist and whether the holidays of its year are known (outside the holiday rule data only
/// weekends move it; an internal mark, never a text).
pub fn abgabe(
    eintraege: &[Value],
    jahr: i32,
    beraten: bool,
    kalender: Option<(&Kalender, Land)>,
) -> Option<(NaiveDate, bool)> {
    let e = |s: &str, k: &str| eintraege.iter().find(|e| e["schluessel"] == s)?[k].as_u64();
    let ende = NaiveDate::from_ymd_opt(jahr, 12, 31)?;
    let roh = if beraten {
        let j = jahr + e("beraten", "februar_des_jahres_nach_ablauf")? as i32;
        NaiveDate::from_ymd_opt(j, 3, 1)?.pred_opt()?
    } else {
        // Seven months after the end of the year: the last day of July.
        let m = e("regelfrist", "monate_nach_ablauf")? as u32;
        (ende + chrono::Days::new(1))
            .checked_add_months(Months::new(m))?
            .pred_opt()?
    };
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
