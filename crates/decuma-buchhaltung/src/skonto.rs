//! Skonto at a payment (Books 4, #124, ADR 0031; kb buchfuehrung/skonto-anzahlung-forderungsausfall.md):
//! the terms of the Beleg of an Offener Posten, the check that a payment is inside them, and the
//! correction lines: the deduction split into Entgelt and tax per rate of the Rechnung's lines,
//! dated on the payment day (§ 17 Abs. 1 Satz 8 UStG).

use chrono::NaiveDate;
use decuma_commands::{Ctx, Error};
use decuma_core::Betrag;
use serde::{Deserialize, Serialize};

use crate::ausgaben::{self, Anteil};
use crate::journal::{self, Basis, Seite, Zeile};
use crate::regeln::Tage;
use crate::zahlung::{Art, OffenerPosten};
use crate::{betrieb, validation};

/// The agreed cash discount: `prozent` of the gross amount when paid within `tage` days of the
/// Belegdatum (no `tage`: the terms state no period).
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Skonto {
    pub prozent: Betrag,
    #[serde(default)]
    pub tage: Option<i64>,
}

/// The terms of a Posten from the current Belegdaten of its first Beleg, with its Belegdatum.
pub(crate) async fn bedingungen(ctx: &mut Ctx, p: &OffenerPosten) -> Result<Option<(Skonto, NaiveDate)>, Error> {
    let Some(beleg) = p.beleg_ids.first() else {
        return Ok(None);
    };
    let f: Option<serde_json::Value> = sqlx::query_scalar(
        "select felder from belegdaten where beleg_id = $1 order by erfasst_am desc, id desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?;
    let Some(f) = f else { return Ok(None) };
    let s: Option<Skonto> = serde_json::from_value(f["skonto"]["wert"].clone()).ok();
    Ok(s.map(|s| (s, p.datum)))
}

/// The deduction the terms allow for a payment of `betrag` on `tag`, when it equals the
/// difference to the remainder and lies inside the period: Some(deduction).
pub(crate) async fn im_rahmen(
    ctx: &mut Ctx,
    p: &OffenerPosten,
    betrag: Betrag,
    tag: NaiveDate,
) -> Result<Option<(Betrag, bool)>, Error> {
    let Some((s, belegdatum)) = bedingungen(ctx, p).await? else {
        return Ok(None);
    };
    let abzug = ausgaben::skonto(p.betrag, s.prozent);
    if p.rest - betrag != abzug || p.rest != p.betrag {
        return Ok(None);
    }
    Ok(Some((abzug, ausgaben::in_frist(belegdatum, s.tage, tag))))
}

type ZeileRow = (String, String, Betrag, Option<String>, Option<String>);

/// The correction lines of a Skonto of `abzug` on Posten `p` paid on `tag`.
pub(crate) async fn zeilen(
    ctx: &mut Ctx,
    p: &OffenerPosten,
    abzug: Betrag,
    tag: NaiveDate,
) -> Result<Vec<Zeile>, Error> {
    if p.art == Art::Forderung && crate::regeln::status(ctx, tag).await?.ist {
        return Err(validation(
            "a Skonto on own revenue under Istversteuerung is not booked by this product",
            "Ein Skonto auf eigene Umsätze bei Istversteuerung bucht dieses Produkt nicht.",
        )
        .next("Record the payment received without differenz and clarify the rest with your Steuerberater.")
        .next_de("Erfasse die erhaltene Zahlung ohne differenz und kläre den Rest mit deinem Steuerberater."));
    }
    let art = p.art;
    korrektur(
        ctx,
        p,
        abzug,
        tag,
        if art == Art::Verbindlichkeit {
            Seite::Haben
        } else {
            Seite::Soll
        },
        &["VST_19", "VST_7", "UST_19", "UST_7"],
        |key, konto| {
            match (art, key) {
                // § 255 Abs. 1 Satz 3 HGB: Skonto on an asset reduces its acquisition cost.
                (Art::Verbindlichkeit, _) if konto.starts_with('0') => konto.to_string(),
                (Art::Verbindlichkeit, "VST_7") => "5731".into(),
                (Art::Verbindlichkeit, _) => "5736".into(),
                (Art::Forderung, "UST_7") => "4731".into(),
                (Art::Forderung, "KLEINUNTERNEHMER") => "4730".into(),
                (Art::Forderung, _) => "4736".into(),
            }
        },
    )
    .await
}

/// Lines that change the base of a Rechnung by `abzug` on `tag` (§ 17 UStG): split over its lines
/// in proportion to their gross amounts, each part booked on `ziel(key, konto)` on `seite` with the
/// line's key, so its tax is corrected in the period of `tag`.
pub(crate) async fn korrektur(
    ctx: &mut Ctx,
    p: &OffenerPosten,
    abzug: Betrag,
    tag: NaiveDate,
    seite: Seite,
    erlaubt: &[&str],
    ziel: impl Fn(&str, &str) -> String,
) -> Result<Vec<Zeile>, Error> {
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, tag, true).await?;
    let rows: Vec<ZeileRow> = sqlx::query_as(
        "select konto, seite, betrag, steuerschluessel, rolle from buchungszeile where buchung_id = $1 order by pos",
    )
    .bind(p.buchung_id)
    .fetch_all(ctx.db())
    .await?;
    // Gross per base line: the base plus the tax lines of the same key (one key per line of the
    // capture; lines of the same key share their tax, so they are taken together).
    let mut teile: Vec<(String, String, Betrag)> = vec![];
    for (konto, _, betrag, key, rolle) in &rows {
        let Some(key) = key else { continue };
        match rolle.as_deref() {
            Some("basis") => match teile.iter_mut().find(|t| &t.1 == key) {
                Some(t) => t.2 += *betrag,
                None => teile.push((konto.clone(), key.clone(), *betrag)),
            },
            Some("steuer") | Some("vorsteuer") | Some("nicht_abziehbar") => {
                if let Some(t) = teile.iter_mut().find(|t| &t.1 == key) {
                    t.2 += *betrag;
                }
            }
            _ => {}
        }
    }
    let mut anteile = vec![];
    for (_, key, brutto) in &teile {
        let r = plan.regel(key)?;
        let ok = erlaubt.contains(&key.as_str());
        if !ok {
            return Err(validation(
                format!("a change of the base of a line with {key} is not booked by this product"),
                format!("Eine Änderung der Bemessungsgrundlage einer Zeile mit {key} bucht dieses Produkt nicht."),
            )
            .next("Record the payment without differenz; clarify the rest with your Steuerberater.")
            .next_de("Erfasse die Zahlung ohne differenz; kläre den Rest mit deinem Steuerberater."));
        }
        anteile.push(Anteil {
            brutto: *brutto,
            satz: r.satz,
        });
    }
    let tage = Tage {
        leistung: Some(tag),
        rechnung: Some(tag),
        erhalten: Some(tag),
        eingang: Some(tag),
    };
    let mut out = vec![];
    for ((konto, key, _), (entgelt, steuer)) in teile.iter().zip(ausgaben::aufteilen(abzug, &anteile)) {
        // `ziel` names the Konto of the line itself or an SKR04 Konto of the code.
        let ziel = match ziel(key, konto) {
            z if &z == konto => z,
            z => plan.konto_der_regel(&z)?,
        };
        let a = journal::ableiten(
            &plan,
            &Basis {
                konto: ziel,
                seite,
                betrag: entgelt + steuer,
                ist_brutto: true,
                steuer: None,
                schluessel: key.clone(),
                vorsteuer_abziehbar: true,
                kostenstelle_id: None,
            },
            &tage,
        )?;
        out.extend(a.zeilen);
    }
    Ok(out)
}

/// `differenz: "skonto"`: the payment must be inside the terms; returns the correction lines.
pub(crate) async fn pruefen_und_zeilen(
    ctx: &mut Ctx,
    p: &OffenerPosten,
    betrag: Betrag,
    tag: NaiveDate,
) -> Result<Vec<Zeile>, Error> {
    match im_rahmen(ctx, p, betrag, tag).await? {
        Some((abzug, true)) => zeilen(ctx, p, abzug, tag).await,
        Some((_, false)) => Err(validation(
            format!("paid on {tag}, after the Skonto period of the Beleg"),
            format!("Am {tag} bezahlt, nach der Skontofrist des Belegs."),
        )
        .next("Leave the rest open (rest_offen) or ask the other side about it.")
        .next_de("Lass den Rest offen (rest_offen) oder kläre ihn mit der Gegenseite.")),
        None => Err(validation(
            "the difference is not the Skonto the terms of the Beleg allow (or the Beleg states no terms)",
            "Die Differenz ist nicht das Skonto, das die Bedingungen des Belegs erlauben (oder der Beleg nennt keine).",
        )
        .next("Enter the terms in the Belegdaten (skonto) or choose another answer.")
        .next_de("Trag die Bedingungen in die Belegdaten ein (skonto) oder wähle eine andere Antwort.")),
    }
}

/// A difference that is the Skonto of the terms but paid after their period: warns
/// `skonto_ausserhalb_der_frist` and books nothing as Skonto. True when it warned.
pub(crate) async fn ausserhalb(
    ctx: &mut Ctx,
    p: &OffenerPosten,
    betrag: Betrag,
    tag: NaiveDate,
) -> Result<bool, Error> {
    if let Some((abzug, false)) = im_rahmen(ctx, p, betrag, tag).await? {
        ctx.warn(
            "skonto_ausserhalb_der_frist",
            &format!("The difference of {abzug} is the Skonto of the Beleg, but paid on {tag}, after its period; the rest stays open."),
            &format!("Die Differenz von {abzug} ist das Skonto des Belegs, aber am {tag} bezahlt, nach der Frist; der Rest bleibt offen."),
        );
        return Ok(true);
    }
    Ok(false)
}

/// `differenz: "kleindifferenz"`: the rest left after a payment of `betrag` is waived for good
/// (verdict 5b; kb buchfuehrung/skonto-anzahlung-forderungsausfall.md, Kleindifferenzen). The answer
/// is the person's confirmation of the waiver (on the Eingangsseite the supplier's). Up to the
/// product's limit only; the base and tax change in the month of the payment (§ 17 Abs. 1 Satz 8
/// UStG): own Forderung on Erlösschmälerungen 4720 / 4710 (Kz 81 or 86), Verbindlichkeit on Nachlässe
/// 5720 / 5710 (Kz 66).
pub(crate) async fn kleindifferenz(
    ctx: &mut Ctx,
    p: &OffenerPosten,
    betrag: Betrag,
    tag: NaiveDate,
) -> Result<Vec<Zeile>, Error> {
    let Some(rest) = ausgaben::kleindifferenz(p.rest - betrag, ausgaben::KLEINDIFFERENZ_GRENZE, true) else {
        return Err(validation(
            format!(
                "the rest of {} is no Kleindifferenz: more than nothing and at most {}",
                p.rest - betrag,
                ausgaben::KLEINDIFFERENZ_GRENZE
            ),
            format!(
                "Der Rest von {} ist keine Kleindifferenz: mehr als null und höchstens {}.",
                p.rest - betrag,
                ausgaben::KLEINDIFFERENZ_GRENZE
            ),
        )
        .next("Leave the rest open (rest_offen) or clarify it with the other side.")
        .next_de("Lass den Rest offen (rest_offen) oder kläre ihn mit der Gegenseite."));
    };
    if p.art == Art::Forderung && crate::regeln::status(ctx, tag).await?.ist {
        return Err(validation(
            "a waived rest of own revenue under Istversteuerung is not booked by this product",
            "Einen erlassenen Rest auf eigene Umsätze bei Istversteuerung bucht dieses Produkt nicht.",
        )
        .next("Record the payment received without differenz and leave the rest open.")
        .next_de("Erfasse die erhaltene Zahlung ohne differenz und lass den Rest offen."));
    }
    let art = p.art;
    korrektur(
        ctx,
        p,
        rest,
        tag,
        if art == Art::Verbindlichkeit {
            Seite::Haben
        } else {
            Seite::Soll
        },
        &["VST_19", "VST_7", "UST_19", "UST_7"],
        |key, konto| {
            match (art, key) {
                // § 255 Abs. 1 Satz 3 HGB: a reduction of the price of an asset reduces its cost.
                (Art::Verbindlichkeit, _) if konto.starts_with('0') => konto.to_string(),
                (Art::Verbindlichkeit, "VST_7") => "5710".into(),
                (Art::Verbindlichkeit, _) => "5720".into(),
                (Art::Forderung, "UST_7") => "4710".into(),
                (Art::Forderung, _) => "4720".into(),
            }
        },
    )
    .await
}
