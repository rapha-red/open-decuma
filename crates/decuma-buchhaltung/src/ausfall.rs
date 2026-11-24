//! Forderungsausfall (Books 4, #124, ADR 0031; kb buchfuehrung/skonto-anzahlung-forderungsausfall.md,
//! § 17 Abs. 2 Nr. 1 UStG): a Command with a required Begründung writes off the remainder of a
//! Forderung and corrects the Umsatzsteuer on the day the person names; a later payment posts the
//! reversal as a Buchung of its own.

use chrono::NaiveDate;
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

use crate::journal::{self, Neu, Seite, Zeile};
use crate::skonto::korrektur;
use crate::zahlung::{self, Art, OffenerPosten, Weg};
use crate::{betrieb, validation};

/// Why the remainder is written off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Grund {
    /// Insolvency proceedings were opened over the debtor's assets on `datum` (Abschnitt 17.1
    /// Abs. 16 UStAE: uncollectable in full at the latest then).
    Insolvenz,
    /// The person decided that the Entgelt is uncollectable (Abschnitt 17.1 Abs. 5 UStAE).
    Uneinbringlich,
}

impl Grund {
    fn as_str(self) -> &'static str {
        match self {
            Grund::Insolvenz => "insolvenz",
            Grund::Uneinbringlich => "uneinbringlich",
        }
    }
}

const SCHLUESSEL: [&str; 4] = ["UST_19", "UST_7", "KLEINUNTERNEHMER", "FREI_OHNE_VST"];

/// The write-off of a Posten that is not reversed: (buchung_id, datum, grund, betrag).
pub(crate) async fn der_posten(
    ctx: &mut Ctx,
    posten: Uuid,
) -> Result<Option<(Uuid, NaiveDate, String, Betrag)>, Error> {
    Ok(sqlx::query_as(
        "select a.buchung_id, a.datum, a.grund, a.betrag from forderungsausfall a
         where a.posten_id = $1 and not exists (select 1 from buchung s where s.storno_von = a.buchung_id)",
    )
    .bind(posten)
    .fetch_optional(ctx.db())
    .await?)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AusbuchenPayload {
    pub posten_id: Uuid,
    pub datum: NaiveDate,
    pub grund: Grund,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Ausgebucht {
    pub buchung_id: Uuid,
    pub nummer: i64,
    pub posten_id: Uuid,
}

/// `forderung.ausbuchen`.
pub struct ForderungAusbuchen;

impl Command for ForderungAusbuchen {
    const NAME: &'static str = "forderung.ausbuchen";
    const DESCRIPTION: &'static str = "Write off the remainder of a Forderung that is uncollectable (Begründung required): Forderungsverluste and the correction of the Umsatzsteuer on the day named (§ 17 Abs. 2 Nr. 1 UStG). A later payment posts the reversal.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    const IDEMPOTENT: bool = true;
    type Payload = AusbuchenPayload;
    type Output = Ausgebucht;
    async fn handle(p: AusbuchenPayload, ctx: &mut Ctx) -> Result<Ausgebucht, Error> {
        let b = betrieb(ctx, None).await?;
        let begruendung = ctx.begruendung().map(str::trim).unwrap_or_default().to_string();
        if begruendung.is_empty() {
            return Err(validation(
                "a Forderungsausfall needs a Begründung",
                "Ein Forderungsausfall braucht eine Begründung.",
            )
            .next("Give the reason (begruendung), for example the court order or why the Entgelt cannot be collected.")
            .next_de("Gib die Begründung an (begruendung), etwa den Beschluss des Gerichts oder warum das Entgelt nicht einzutreiben ist."));
        }
        let op = zahlung::einer(ctx, p.posten_id).await?;
        if op.art != Art::Forderung {
            return Err(validation(
                "only a Forderung is written off",
                "Ausgebucht wird nur eine Forderung.",
            ));
        }
        if der_posten(ctx, op.posten_id).await?.is_some() {
            return Err(Error::new(Code::Conflict, "this Forderung is written off already")
                .de("Diese Forderung ist schon ausgebucht.")
                .next("A payment received later posts the reversal (zahlung.erfassen).")
                .next_de("Eine spätere Zahlung bucht die Gegenberichtigung (zahlung.erfassen)."));
        }
        if op.rest <= Betrag::ZERO {
            return Err(zahlung::schon_ausgeglichen(&op));
        }
        if p.datum > ctx.heute() || p.datum < op.datum {
            return Err(validation(
                format!("the day of the write-off lies between {} and today", op.datum),
                format!("Der Tag der Ausbuchung liegt zwischen dem {} und heute.", op.datum),
            ));
        }
        if crate::regeln::status(ctx, p.datum).await?.ist {
            return Err(validation(
                "a Forderungsausfall under Istversteuerung is not booked by this product",
                "Einen Forderungsausfall bei Istversteuerung bucht dieses Produkt nicht.",
            )
            .next("Clarify the booking with your Steuerberater.")
            .next_de("Kläre die Buchung mit deinem Steuerberater."));
        }
        let mut zeilen = korrektur(ctx, &op, op.rest, p.datum, Seite::Soll, &SCHLUESSEL, |key, _| {
            match key {
                "UST_19" => "6936",
                "UST_7" => "6931",
                _ => "6930",
            }
            .into()
        })
        .await?;
        let plan = journal::plan(ctx, b, p.datum, true).await?;
        zeilen.push(geld(&plan.konto_der_rolle("forderungen")?, Seite::Haben, op.rest));
        let (buchung_id, nummer) = journal::buchen(
            ctx,
            &plan,
            Neu {
                betrieb: b,
                datum: p.datum,
                text: format!("Forderungsausfall {}", op.text),
                zeilen,
                belege: op.beleg_ids.clone(),
                vorgang: None,
                storno_von: None,
                korrektur_von: None,
                erfassung: None,
            },
        )
        .await?;
        sqlx::query(
            "insert into forderungsausfall (mandant_id, buchung_id, posten_id, datum, grund, betrag) values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(ctx.target.id())
        .bind(buchung_id)
        .bind(op.posten_id)
        .bind(p.datum)
        .bind(p.grund.as_str())
        .bind(op.rest)
        .execute(ctx.db())
        .await?;
        Ok(Ausgebucht {
            buchung_id,
            nummer,
            posten_id: op.posten_id,
        })
    }
}

fn geld(konto: &str, seite: Seite, betrag: Betrag) -> Zeile {
    Zeile {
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
    }
}

/// A payment received on a Posten written off: the money Konto against Erträge aus abgeschriebenen
/// Forderungen with the Umsatzsteuer of each line, dated on the payment (§ 17 Abs. 2 Nr. 1 Satz 2
/// UStG). Recorded as a payment of the Posten, which stays written off.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn nachzahlung(
    ctx: &mut Ctx,
    op: &OffenerPosten,
    betrag: Betrag,
    tag: NaiveDate,
    weg: Weg,
    konto: &str,
    bankkonto: Option<Uuid>,
    belege: Vec<Uuid>,
) -> Result<(Uuid, i64), Error> {
    let b = betrieb(ctx, None).await?;
    let mut zeilen = korrektur(ctx, op, betrag, tag, Seite::Haben, &SCHLUESSEL, |_, _| "4925".into()).await?;
    zeilen.push(geld(konto, Seite::Soll, betrag));
    let plan = journal::plan(ctx, b, tag, true).await?;
    let mut alle = op.beleg_ids.clone();
    alle.extend(belege);
    let (id, nummer) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: b,
            datum: tag,
            text: format!("Zahlung auf ausgebuchte Forderung {}", op.text),
            zeilen,
            belege: alle,
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: None,
        },
    )
    .await?;
    zahlung::zahlung_eintragen(
        ctx,
        id,
        op.posten_id,
        Art::Forderung,
        betrag,
        tag,
        weg,
        konto,
        bankkonto,
    )
    .await?;
    Ok((id, nummer))
}
