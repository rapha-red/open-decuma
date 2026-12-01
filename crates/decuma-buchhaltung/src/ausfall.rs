//! Forderungsausfall (Books 4, #124, ADR 0031; kb buchfuehrung/skonto-anzahlung-forderungsausfall.md,
//! § 17 Abs. 2 Nr. 1 UStG): a Command with a required Begründung writes off the remainder of a
//! Forderung and corrects the Umsatzsteuer on the day the person names; a later payment posts the
//! reversal as a Buchung of its own.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};

use crate::journal::{self, Neu, Rolle, Seite, Zeile};
use crate::skonto::korrektur;
use crate::zahlung::{self, Art, OffenerPosten, Weg};
use crate::{DE, betrieb, validation};

/// Why the remainder is written off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "AusfallGrund")]
#[serde(rename_all = "snake_case")]
pub enum Grund {
    /// Insolvency proceedings were opened over the debtor's assets on `datum` (Abschnitt 17.1
    /// Abs. 16 UStAE: uncollectable in full at the latest then).
    Insolvenz,
    /// A provisional insolvency administrator was appointed on `datum` with one of the powers of
    /// Abschnitt 17.1 Abs. 12 and 13 UStAE (`befugnis`); uncollectable from the appointment.
    VorlaeufigerVerwalter,
    /// The petition to open insolvency proceedings was dismissed for lack of assets (Abschnitt 17.1
    /// Abs. 16 Satz 3 UStAE).
    AbweisungMangelsMasse,
    /// The person decided that the Entgelt is uncollectable (Abschnitt 17.1 Abs. 5 UStAE); on a
    /// Verbindlichkeit the debtor's decision that it will not be paid (Satz 13).
    Uneinbringlich,
}

/// The powers of a provisional insolvency administrator the court order names (Abschnitt 17.1
/// Abs. 12 and 13 UStAE); `keine` (none of them, or the petition only) makes nothing uncollectable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Befugnis {
    /// § 22 Abs. 1 InsO, the administrative and disposal power passes (Abs. 12 Satz 2).
    Stark,
    /// General reservation of consent (Abs. 13).
    Zustimmungsvorbehalt,
    /// The right to collect receivables (Abs. 13).
    Forderungseinzug,
    /// Authorised to manage the cash (Abs. 13).
    Kassenfuehrung,
    Keine,
}

/// Events of an insolvency of the debtor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Insolvenzereignis {
    Antrag,
    VorlaeufigerVerwalter(Befugnis),
    Eroeffnung,
    AbweisungMangelsMasse,
}

/// Whether an event makes the Entgelt uncollectable in its period (Abschnitt 17.1 Abs. 16 Satz 1
/// to 3 UStAE): a provisional administrator with a power of Abs. 12 or 13, the opening, the
/// dismissal for lack of assets. The petition alone does not (an earlier uncollectability would be
/// the person's judgement). A Posten written off already is not written off again.
pub fn macht_uneinbringlich(e: Insolvenzereignis) -> bool {
    !matches!(
        e,
        Insolvenzereignis::Antrag | Insolvenzereignis::VorlaeufigerVerwalter(Befugnis::Keine)
    )
}

impl Grund {
    fn as_str(self) -> &'static str {
        match self {
            Grund::Insolvenz => "insolvenz",
            Grund::VorlaeufigerVerwalter => "vorlaeufiger_verwalter",
            Grund::AbweisungMangelsMasse => "abweisung_mangels_masse",
            Grund::Uneinbringlich => "uneinbringlich",
        }
    }
}

const SCHLUESSEL: [&str; 4] = ["UST_19", "UST_7", "KLEINUNTERNEHMER", "FREI_OHNE_VST"];

/// The final loss of a receivable that carries an Einzelwertberichtigung (kb jahresabschluss/
/// abschlussbuchungen.md, Abschnitt 5; verdict of 2026-11-25): of the net rest N and the
/// Wertberichtigung E, V = min(E, N) is taken from the Wertberichtigung, N - V is a
/// Forderungsverlust, E - V is released in the same step. Returns (V, N - V, E - V).
pub fn wertberichtigung_teilen(netto: Betrag, wertberichtigung: Betrag) -> (Betrag, Betrag, Betrag) {
    let v = wertberichtigung.min(netto).max(Betrag::ZERO);
    (v, netto - v, wertberichtigung - v)
}

/// The Einzelwertberichtigung posted for a Forderung in an earlier year: the person's answer
/// naming the Posten (closing.set_input einzelwertberichtigung with posten_id) whose closing entry
/// is posted and not replaced.
async fn wertberichtigung(ctx: &mut Ctx, betrieb: Uuid, posten: Uuid, vor: i32) -> Result<Betrag, Error> {
    let e: Option<Option<Betrag>> = sqlx::query_scalar(
        "select (a.wert->>'betrag')::numeric from abschluss_angabe a
         where a.betrieb_id = $1 and a.schluessel = 'einzelwertberichtigung' and a.wert->>'posten_id' = $2 and a.jahr < $3
           and a.nr = (select max(x.nr) from abschluss_angabe x where x.betrieb_id = a.betrieb_id and x.jahr = a.jahr and x.schluessel = a.schluessel)
           and exists (select 1 from abschlussbuchung b where b.betrieb_id = a.betrieb_id and b.jahr = a.jahr and b.schluessel = 'einzelwertberichtigung'
                         and not exists (select 1 from abschlussbuchung r where r.ersetzt = b.id))
         order by a.jahr desc limit 1",
    )
    .bind(betrieb)
    .bind(posten.to_string())
    .bind(vor)
    .fetch_optional(ctx.db())
    .await?;
    Ok(e.flatten().unwrap_or_default())
}

/// The Konten of the Wertberichtigung and of its release from the rule data of the year-end.
async fn wertberichtigung_konten(
    ctx: &mut Ctx,
    plan: &journal::Plan,
    tag: NaiveDate,
) -> Result<(String, String), Error> {
    let v = crate::regeln::version(ctx, "abschluss", "jahresabschluss", tag).await?;
    let k = v
        .inhalt
        .iter()
        .find(|e| e["schluessel"] == "konten")
        .ok_or_else(|| Error::new(Code::Internal, "abschluss jahresabschluss konten"))?;
    let nr = |f: &str| {
        k[f].as_str()
            .map(str::to_string)
            .ok_or_else(|| Error::new(Code::Internal, format!("abschluss konten {f}")))
    };
    Ok((
        plan.konto_der_regel(&nr("einzelwertberichtigung")?)?,
        plan.konto_der_regel(&nr("einzelwertberichtigung_aufloesung")?)?,
    ))
}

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
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Uuid,
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    #[serde(rename = "reason")]
    pub grund: Grund,
    /// With `vorlaeufiger_verwalter`: the powers the court order names.
    #[serde(default)]
    pub befugnis: Option<Befugnis>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Ausgebucht {
    pub buchung_id: Uuid,
    #[serde(rename = "number")]
    pub nummer: i64,
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Uuid,
}

/// `receivable.write_off`.
pub struct ForderungAusbuchen;

impl Command for ForderungAusbuchen {
    const NAME: &'static str = "receivable.write_off";
    const DESCRIPTION: &'static str = "Write off the remainder of a Forderung that is uncollectable (Begründung required): Forderungsverluste and the correction of the Umsatzsteuer on the day named (§ 17 Abs. 2 Nr. 1 UStG); an Einzelwertberichtigung of an earlier year is used first and its excess released. A later payment posts the reversal.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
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
            .next("Give the reason as the call's rationale, for example the court order or why the Entgelt cannot be collected.")
            .next_de("Gib die Begründung an (rationale), etwa den Beschluss des Gerichts oder warum das Entgelt nicht einzutreiben ist."));
        }
        let op = zahlung::einer(ctx, p.posten_id).await?;
        if op.art != Art::Forderung {
            return Err(validation(
                "only a Forderung is written off; a Verbindlichkeit is written off as such (payable.write_off)",
                "Ausgebucht wird nur eine Forderung; eine Verbindlichkeit buchst du als Verbindlichkeit aus (payable.write_off).",
            ));
        }
        if p.grund == Grund::VorlaeufigerVerwalter
            && !macht_uneinbringlich(Insolvenzereignis::VorlaeufigerVerwalter(
                p.befugnis.unwrap_or(Befugnis::Keine),
            ))
        {
            return Err(validation(
                "a provisional administrator makes the Entgelt uncollectable only with one of the powers of Abschnitt 17.1 Abs. 12 and 13 UStAE",
                "Ein vorläufiger Insolvenzverwalter macht das Entgelt nur mit einer der Befugnisse aus Abschnitt 17.1 Abs. 12 und 13 UStAE uneinbringlich.",
            )
            .next("Give befugnis as the court order names it; without one, write off at the opening or the dismissal of the petition.")
            .next_de("Gib die Befugnis laut Beschluss an; ohne eine buchst du bei der Eröffnung oder der Abweisung des Antrags aus."));
        }
        if der_posten(ctx, op.posten_id).await?.is_some() {
            return Err(Error::new(Code::Conflict, "this Forderung is written off already")
                .de("Diese Forderung ist schon ausgebucht.")
                .next("A payment received later posts the reversal (payment.record).")
                .next_de("Eine spätere Zahlung bucht die Gegenberichtigung."));
        }
        if op.rest <= Betrag::ZERO {
            return Err(zahlung::schon_ausgeglichen(&op));
        }
        if p.datum > ctx.heute() || p.datum < op.datum {
            return Err(validation(
                format!("the day of the write-off lies between {} and today", op.datum),
                format!(
                    "Der Tag der Ausbuchung liegt zwischen dem {} und heute.",
                    DE.tag(op.datum)
                ),
            ));
        }
        if crate::regeln::status(ctx, p.datum).await?.ist {
            return Err(validation(
                "a Forderungsausfall under Istversteuerung is not booked by this product",
                "Einen Forderungsausfall bei Istversteuerung bucht dieses Produkt nicht.",
            )
            .next("That depends on your case. Decuma does not decide it. Book it by hand (buchung.post).")
            .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche es von Hand."));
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
        // With an Einzelwertberichtigung of an earlier year, V of the net rest is taken from it and
        // only N - V is a Forderungsverlust; the base of the Umsatzsteuer stays N in full (the
        // part against the Wertberichtigung keeps its key, so Kennzahl 50 shows the whole N).
        let e = wertberichtigung(ctx, b, op.posten_id, p.datum.year()).await?;
        if e > Betrag::ZERO {
            let (ewb, aufloesung) = wertberichtigung_konten(ctx, &plan, p.datum).await?;
            let netto: Betrag = zeilen
                .iter()
                .filter(|z| z.rolle == Some(Rolle::Basis))
                .map(|z| z.betrag)
                .sum();
            let (mut v, _, rest) = wertberichtigung_teilen(netto, e);
            let mut neu = vec![];
            for z in zeilen.iter_mut().filter(|z| z.rolle == Some(Rolle::Basis)) {
                let x = v.min(z.betrag);
                if x > Betrag::ZERO {
                    z.betrag -= x;
                    v -= x;
                    neu.push(Zeile {
                        konto: ewb.clone(),
                        betrag: x,
                        ..z.clone()
                    });
                }
            }
            zeilen.retain(|z| z.betrag > Betrag::ZERO);
            zeilen.extend(neu);
            if rest > Betrag::ZERO {
                zeilen.push(geld(&ewb, Seite::Soll, rest));
                zeilen.push(geld(&aufloesung, Seite::Haben, rest));
            }
        }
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

pub(crate) fn geld(konto: &str, seite: Seite, betrag: Betrag) -> Zeile {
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

/// The Kleindifferenz parameter of the day (rule data `grenze` `kleindifferenz`, entry `angebot`):
/// up to it the Abgleich offers `open_item.write_off_remainder`; it never clears anything by itself.
pub async fn kleindifferenz_grenze(ctx: &mut Ctx, tag: NaiveDate) -> Result<Betrag, Error> {
    let v = crate::regeln::version(ctx, "grenze", "kleindifferenz", tag).await?;
    v.inhalt
        .iter()
        .find(|e| e["schluessel"] == "angebot")
        .and_then(|e| e["betrag"].as_str()?.parse().ok())
        .ok_or_else(|| crate::internal("grenze kleindifferenz angebot"))
}

/// After a payment: an own Forderung left with a rest within the Kleindifferenz parameter emits
/// `open_item.remainder_open` (posten_id, rest, datum of the payment). The shipped Regel
/// `kleindifferenz_erlassen` (off by default) answers it with `open_item.write_off_remainder`; a
/// Verbindlichkeit never emits it, the supplier's waiver needs the person.
pub(crate) async fn rest_offen_melden(ctx: &mut Ctx, posten: Uuid, datum: NaiveDate) -> Result<(), Error> {
    let op = zahlung::einer(ctx, posten).await?;
    if op.art == Art::Forderung
        && op.ausfall.is_none()
        && crate::ausgaben::rest_erlassen_anbieten(op.rest, kleindifferenz_grenze(ctx, datum).await?)
    {
        ctx.emit(
            "open_item.remainder_open",
            serde_json::json!({ "posten_id": posten, "rest": op.rest.to_string(), "datum": datum, "art": "forderung" }),
        );
    }
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ErlassenPayload {
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Uuid,
    /// The day of the waiver: it decides the Voranmeldungszeitraum of the change of the base.
    #[serde(rename = "date")]
    pub datum: NaiveDate,
    /// Verbindlichkeit: the person confirms that the supplier waived the rest.
    #[serde(default)]
    pub lieferant_verzichtet: bool,
    /// Whether the waiver has a business reason (a rebate, goodwill, a dispute). Asked when the
    /// profit is determined by an Einnahmenüberschussrechnung and the rest is above the small
    /// difference of the Abgleich; a waiver for private reasons is not booked.
    #[serde(default)]
    pub business_reason: Option<bool>,
}

/// `open_item.write_off_remainder`.
pub struct RestErlassen;

impl Command for RestErlassen {
    const NAME: &'static str = "open_item.write_off_remainder";
    const DESCRIPTION: &'static str = "Waive the remainder of an Offener Posten for good (Begründung required): a change of the base (§ 17 Abs. 1 UStG) split by the rates of the Rechnung and declared in the period of the day named; own Forderung on Erlösschmälerungen, a supplier's waiver (confirmed) on Nachlässe. Not for an uncollectable Forderung (receivable.write_off).";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = ErlassenPayload;
    type Output = Ausgebucht;
    async fn handle(p: ErlassenPayload, ctx: &mut Ctx) -> Result<Ausgebucht, Error> {
        let b = betrieb(ctx, None).await?;
        let begruendung = ctx.begruendung().map(str::trim).unwrap_or_default().to_string();
        if begruendung.is_empty() {
            return Err(validation(
                "waiving a rest needs a Begründung",
                "Einen Rest zu erlassen braucht eine Begründung.",
            )
            .next("Give the reason as the call's rationale, for example the agreement with the other side.")
            .next_de("Gib die Begründung an (rationale), etwa die Vereinbarung mit der Gegenseite."));
        }
        let op = zahlung::einer(ctx, p.posten_id).await?;
        if op.ausfall.is_some() || op.rest <= Betrag::ZERO {
            return Err(zahlung::schon_ausgeglichen(&op));
        }
        if op.art == Art::Anzahlung {
            return Err(crate::skonto::nicht_fuer_anzahlung());
        }
        // A Regel waives only the Mandant's own Forderung, and only within the Kleindifferenz
        // parameter; the supplier's waiver needs a person.
        if matches!(ctx.actor, decuma_commands::Actor::Regel { .. })
            && (op.art != Art::Forderung
                || !crate::ausgaben::rest_erlassen_anbieten(op.rest, kleindifferenz_grenze(ctx, p.datum).await?))
        {
            return Err(validation(
                "a Regel waives only a rest of an own Forderung within the Kleindifferenz parameter",
                "Eine Regel erlässt nur den Rest einer eigenen Forderung bis zur Kleindifferenz.",
            ));
        }
        if op.art == Art::Verbindlichkeit && !p.lieferant_verzichtet {
            return Err(validation(
                "a rest of a Verbindlichkeit is waived only by the supplier",
                "Den Rest einer Verbindlichkeit erlässt nur der Lieferant.",
            )
            .next("Confirm that the supplier waived the rest (lieferant_verzichtet), or leave it open.")
            .next_de("Bestätige, dass der Lieferant auf den Rest verzichtet hat (lieferant_verzichtet), oder lass ihn offen."));
        }
        // A waiver for private reasons is a withdrawal or a contribution, never booked silently (kb
        // jahresabschluss/euer-und-anlage-aveuer.md, "Ausgleich ohne Leistung").
        let small = crate::ausgaben::rest_erlassen_anbieten(op.rest, kleindifferenz_grenze(ctx, p.datum).await?);
        if p.business_reason == Some(false) {
            return Err(Error::new(
                Code::NeedsHuman,
                "a rest waived for private reasons is not booked by this product",
            )
            .de("Einen Rest, auf den aus privaten Gründen verzichtet wird, bucht dieses Produkt nicht.")
            .next("That depends on your case. Decuma does not decide it. Ask a tax adviser; until then the rest stays open.")
            .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Lass dich steuerlich beraten; bis dahin bleibt der Rest offen."));
        }
        if p.business_reason.is_none()
            && !small
            && decuma_mandant::mandant::gewinnermittlung(ctx, p.datum).await?
                == Some(decuma_mandant::mandant::Gewinnermittlung::Einnahmenueberschuss)
        {
            return Err(validation(
                "say whether the rest is waived for a business reason or for private reasons",
                "Gib an, ob auf den Rest aus betrieblichem oder aus privatem Grund verzichtet wird.",
            )
            .next("Send business_reason: true for a business reason (a rebate, goodwill, a dispute), false for private reasons.")
            .next_de("Bestätige den betrieblichen Grund (etwa Nachlass, Kulanz, Streit), oder lass den Rest offen, wenn der Grund privat ist."));
        }
        if p.datum > ctx.heute() || p.datum < op.datum {
            return Err(validation(
                format!("the day of the waiver lies between {} and today", op.datum),
                format!(
                    "Der Tag des Erlasses liegt zwischen dem {} und heute.",
                    DE.tag(op.datum)
                ),
            ));
        }
        if op.art == Art::Forderung && crate::regeln::status(ctx, p.datum).await?.ist {
            return Err(validation(
                "a waived rest of own revenue under Istversteuerung is not booked by this product",
                "Einen erlassenen Rest auf eigene Umsätze bei Istversteuerung bucht dieses Produkt nicht.",
            )
            .next("That depends on your case. Decuma does not decide it. Leave the rest open.")
            .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Lass den Rest offen."));
        }
        if let Some((meldung, _)) = journal::festgeschrieben(ctx, &[p.datum]).await?.into_iter().next() {
            return Err(Error::new(
                Code::Conflict,
                format!("the waiver counts in the period of its day, and {meldung} is already filed"),
            )
            .de(format!(
                "Der Erlass zählt im Zeitraum seines Tages, und {meldung} ist schon übermittelt."
            ))
            .next("Name the day the waiver was agreed if it lies in an open period; otherwise the filed Meldung needs a Berichtigung first.")
            .next_de("Nenne den Tag, an dem der Erlass vereinbart wurde, wenn er in einem offenen Zeitraum liegt; sonst braucht die übermittelte Meldung zuerst eine Berichtigung."));
        }
        let art = op.art;
        let mut zeilen = korrektur(
            ctx,
            &op,
            op.rest,
            p.datum,
            if art == Art::Forderung {
                Seite::Soll
            } else {
                Seite::Haben
            },
            &["VST_19", "VST_7", "UST_19", "UST_7"],
            |key, konto| {
                match (art, key) {
                    // § 255 Abs. 1 Satz 3 HGB: a reduction of the price of an asset reduces its cost.
                    (Art::Verbindlichkeit, _) if konto.starts_with('0') => konto.to_string(),
                    (Art::Verbindlichkeit, "VST_7") => "5710".into(),
                    (Art::Verbindlichkeit, _) => "5720".into(),
                    (Art::Forderung, "UST_7") => "4710".into(),
                    _ => "4720".into(),
                }
            },
        )
        .await?;
        let plan = journal::plan(ctx, b, p.datum, true).await?;
        let konto = plan.konto_der_rolle(art.rolle())?;
        zeilen.push(geld(
            &konto,
            if art == Art::Forderung {
                Seite::Haben
            } else {
                Seite::Soll
            },
            op.rest,
        ));
        let (buchung_id, nummer) = journal::buchen(
            ctx,
            &plan,
            Neu {
                betrieb: b,
                datum: p.datum,
                text: format!("Rest erlassen {}", op.text),
                zeilen,
                belege: op.beleg_ids.clone(),
                vorgang: None,
                storno_von: None,
                korrektur_von: None,
                erfassung: p.business_reason.map(|b| serde_json::json!({ "business_reason": b })),
            },
        )
        .await?;
        // The waived rest settles the Posten like a payment of the way `erlass`; a Storno of the
        // Buchung reopens it.
        sqlx::query(
            "insert into zahlung (mandant_id, id, buchung_id, posten_id, art, betrag, datum, weg, konto, bankkonto_id, angelegt_am)
             values ($1, $2, $3, $4, $5, $6, $7, 'erlass', $8, null, $9)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(buchung_id)
        .bind(op.posten_id)
        .bind(art.as_str())
        .bind(op.rest)
        .bind(p.datum)
        .bind(&konto)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Ausgebucht {
            buchung_id,
            nummer,
            posten_id: op.posten_id,
        })
    }
}

/// The lines of the debtor's Vorsteuer correction on `betrag` (gross) of Verbindlichkeit `op` on
/// `tag`: per key of the Rechnung the tax share on the Vorsteuer Konto on `seite` (Haben: reduced,
/// Soll: deducted again after a later payment), against the Konto of the line it belongs to.
pub(crate) async fn vorsteuer_zeilen(
    ctx: &mut Ctx,
    op: &OffenerPosten,
    betrag: Betrag,
    tag: NaiveDate,
    seite: Seite,
) -> Result<Vec<Zeile>, Error> {
    let alle = korrektur(ctx, op, betrag, tag, seite, &["VST_19", "VST_7"], |_, konto| {
        konto.to_string()
    })
    .await?;
    let mut out = vec![];
    let mut gegen: Vec<(String, Betrag)> = vec![];
    let mut letzte_basis = String::new();
    for z in alle {
        match z.rolle {
            Some(journal::Rolle::Basis) => letzte_basis = z.konto.clone(),
            Some(journal::Rolle::Vorsteuer) => {
                match gegen.iter_mut().find(|g| g.0 == letzte_basis) {
                    Some(g) => g.1 += z.betrag,
                    None => gegen.push((letzte_basis.clone(), z.betrag)),
                }
                out.push(z);
            }
            _ => {}
        }
    }
    out.extend(gegen.into_iter().map(|(k, b)| geld(&k, seite.gegen(), b)));
    Ok(out)
}

/// `payable.write_off`.
pub struct VerbindlichkeitAusbuchen;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VerbindlichkeitPayload {
    #[serde(rename = "open_item_id", alias = "posten_id")]
    pub posten_id: Uuid,
    /// The day of the decision: the Vorsteuer is corrected in its period.
    #[serde(rename = "date")]
    pub datum: NaiveDate,
}

impl Command for VerbindlichkeitAusbuchen {
    const NAME: &'static str = "payable.write_off";
    const DESCRIPTION: &'static str = "The debtor's decision (Begründung required) that an own Verbindlichkeit will not be paid: the Vorsteuer of its remainder is corrected in the period of the day named (Kennzahl 66 reduced, Kennzahl 37); the debt stays open, a later payment deducts the Vorsteuer of its share again.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = VerbindlichkeitPayload;
    type Output = Ausgebucht;
    async fn handle(p: VerbindlichkeitPayload, ctx: &mut Ctx) -> Result<Ausgebucht, Error> {
        let b = betrieb(ctx, None).await?;
        let begruendung = ctx.begruendung().map(str::trim).unwrap_or_default().to_string();
        if begruendung.is_empty() || matches!(ctx.actor, decuma_commands::Actor::Regel { .. }) {
            return Err(validation(
                "the correction of the Vorsteuer of an unpaid Verbindlichkeit needs a person's reasoned decision",
                "Die Berichtigung der Vorsteuer einer unbezahlten Verbindlichkeit braucht die begründete Entscheidung einer Person.",
            )
            .next("Give the reason (begruendung) why the Verbindlichkeit will not be paid.")
            .next_de("Gib die Begründung an (rationale), warum die Verbindlichkeit nicht bezahlt wird."));
        }
        let op = zahlung::einer(ctx, p.posten_id).await?;
        if op.art != Art::Verbindlichkeit {
            return Err(validation(
                "only a Verbindlichkeit; a Forderung is written off as such (receivable.write_off)",
                "Nur eine Verbindlichkeit; eine Forderung buchst du als Forderung aus (receivable.write_off).",
            ));
        }
        if op.vorsteuer_berichtigt.is_some() {
            return Err(Error::new(
                Code::Conflict,
                "the Vorsteuer of this Verbindlichkeit is corrected already",
            )
            .de("Die Vorsteuer dieser Verbindlichkeit ist schon berichtigt."));
        }
        if op.rest <= Betrag::ZERO {
            return Err(zahlung::schon_ausgeglichen(&op));
        }
        if p.datum > ctx.heute() || p.datum < op.datum {
            return Err(validation(
                format!("the day of the decision lies between {} and today", op.datum),
                format!(
                    "Der Tag der Entscheidung liegt zwischen dem {} und heute.",
                    DE.tag(op.datum)
                ),
            ));
        }
        let zeilen = vorsteuer_zeilen(ctx, &op, op.rest, p.datum, Seite::Haben).await?;
        let plan = journal::plan(ctx, b, p.datum, true).await?;
        let (buchung_id, nummer) = journal::buchen(
            ctx,
            &plan,
            Neu {
                betrieb: b,
                datum: p.datum,
                text: format!("Vorsteuerberichtigung, Verbindlichkeit wird nicht bezahlt: {}", op.text),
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
            "insert into forderungsausfall (mandant_id, buchung_id, posten_id, datum, grund, betrag) values ($1, $2, $3, $4, 'uneinbringlich', $5)",
        )
        .bind(ctx.target.id())
        .bind(buchung_id)
        .bind(op.posten_id)
        .bind(p.datum)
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
