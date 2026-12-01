//! The refund of an earlier payment without an invoice (a credit on the Bankkonto), kb
//! umsatzsteuer/reverse-charge-eingangsleistungen.md, "Zahlung ohne Rechnung und ihre Erstattung":
//! the lines of the payment's Buchung on the other side in the proportion refunded, in the same
//! Kennzahl with a minus (§ 17 Abs. 1 Satz 1, 2, 5 and 8, Abs. 2 Nr. 2 and 3 UStG; not Kennzahl 50 or
//! 37), Kennzahl 67 as far as deducted, in the period of the refund, or of the tax when that arises
//! later (only the remainder then stands there). A foreign currency at the rate of the payment.

use chrono::NaiveDate;
use decuma_commands::{Ctx, Error};
use decuma_core::{Betrag, Uuid};
use rust_decimal::RoundingStrategy;
use serde_json::json;

use crate::abgleich::{self, Lage};
use crate::bank::Bankumsatz;
use crate::journal::{self, Neu, Rolle, Seite, Zeile};
use crate::zahlung::{self, Art, Weg, faellig};
use crate::{DE, betrieb, regeln, validation};

/// The reversed lines of a refund of `amount`, after `before` was refunded of `paid`.
pub fn lines(original: &[Zeile], paid: Betrag, before: Betrag, amount: Betrag, day: NaiveDate) -> Vec<Zeile> {
    let mut out: Vec<Zeile> = original
        .iter()
        .map(|z| Zeile {
            seite: z.seite.gegen(),
            betrag: faellig(z.betrag, before + amount, paid) - faellig(z.betrag, before, paid),
            meldedatum: z.meldedatum.map(|m| m.max(day)),
            ..z.clone()
        })
        .filter(|z| !z.betrag.is_zero())
        .collect();
    // Several lines rounded apart: the cent goes to the first base.
    let off = journal::saldo(&out) + amount;
    if !off.is_zero()
        && let Some(z) = out.iter_mut().find(|z| z.rolle == Some(Rolle::Basis))
    {
        z.betrag += if z.seite == Seite::Haben { off } else { -off };
    }
    out
}

/// The refunded base in euro: the share of the amount in the foreign currency at the rate of the
/// payment (Abschnitt 16.4 Abs. 1 Satz 2, 13.5 Abs. 7 UStAE).
pub fn base(paid: Betrag, paid_in_currency: Betrag, refunded_in_currency: Betrag) -> Betrag {
    (paid * refunded_in_currency / paid_in_currency).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// A refund needs its payment in these books and stays within it; else it is asked, nothing is
/// booked and it is no income (catalog ustva-rc-erstattung-003).
pub fn check(paid: Option<Betrag>, before: Betrag, amount: Betrag) -> Result<(), Error> {
    match paid {
        None => Err(validation(
            "which earlier payment does this credit refund? Without it nothing is booked",
            "Welche frühere Zahlung wird damit erstattet? Ohne sie wird nichts gebucht.",
        )
        .next("Give refund_of, the bank_transaction_id of that payment; if it is not in these books, the Bankumsatz stays open.")
        .next_de("Wähle die frühere Zahlung. Steht sie nicht in diesen Büchern, bleibt der Bankumsatz offen.")),
        Some(p) if before + amount > p => Err(validation(
            format!("with this credit {} of the payment of {p} would be refunded, more than was paid", before + amount),
            format!("Mit dieser Gutschrift wären {} von gezahlten {} erstattet, also mehr als gezahlt wurde.", DE.eur(before + amount), DE.eur(p)),
        )
        .next("Check the payment this credit refunds and what the excess is; until then the Bankumsatz stays open.")
        .next_de("Prüfe, welche Zahlung erstattet wird und was der Mehrbetrag ist; bis dahin bleibt der Bankumsatz offen.")),
        Some(_) => Ok(()),
    }
}

/// An earlier payment a credit may refund.
#[derive(Clone, Debug, serde::Serialize, schemars::JsonSchema)]
pub struct RefundablePayment {
    pub bank_transaction_id: Uuid,
    pub date: NaiveDate,
    pub name: Option<String>,
    pub amount: Betrag,
    /// What is not refunded yet.
    pub remainder: Betrag,
    /// The payment was in this currency: refund_in_currency is needed when the statement of the
    /// refund does not name it.
    pub currency: Option<String>,
    pub paid_in_currency: Option<Betrag>,
}

struct Payment {
    buchung_id: Uuid,
    konto: String,
    belege: Vec<Uuid>,
    paid: Betrag,
    before: Betrag,
}

/// The Buchung of a debit paid at once (no Posten, no tax of the recipient's invoice).
async fn payment(ctx: &mut Ctx, l: &Lage, umsatz: Uuid) -> Result<Option<Payment>, Error> {
    let links: Vec<_> = l.links.iter().filter(|z| z.lebt && z.umsatz_id == umsatz).collect();
    let [z] = links.as_slice() else { return Ok(None) };
    let row: Option<(String, Betrag)> = sqlx::query_as(
        "select konto, betrag from zahlung where buchung_id = $1 and posten_id = $1 and art = 'verbindlichkeit' and betrag > 0",
    )
    .bind(z.buchung_id)
    .fetch_optional(ctx.db())
    .await?;
    let Some((konto, paid)) = row else { return Ok(None) };
    let before: Betrag = sqlx::query_scalar(
        "select coalesce(sum((b.erfassung->>'refund_base')::numeric), 0) from buchung b
         where b.erfassung->>'refund_of' = $1 and b.storno_von is null
           and not exists (select 1 from buchung s where s.storno_von = b.id)",
    )
    .bind(z.buchung_id.to_string())
    .fetch_one(ctx.db())
    .await?;
    let belege = sqlx::query_scalar("select beleg_id from buchung_beleg where buchung_id = $1")
        .bind(z.buchung_id)
        .fetch_all(ctx.db())
        .await?;
    Ok(Some(Payment {
        buchung_id: z.buchung_id,
        konto,
        belege,
        paid,
        before,
    }))
}

/// The earlier payments to the other side of a credit with at least its amount not refunded.
pub(crate) async fn candidates(ctx: &mut Ctx, l: &Lage, u: &Bankumsatz) -> Result<Vec<RefundablePayment>, Error> {
    let mut out = vec![];
    if u.betrag <= Betrag::ZERO || !l.zugeordnet(u.umsatz_id).is_zero() {
        return Ok(out);
    }
    let hidden = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    let same = |a: &Option<String>, b: &Option<String>| matches!((a, b), (Some(a), Some(b)) if !a.trim().is_empty() && a.trim().eq_ignore_ascii_case(b.trim()));
    for v in l
        .umsaetze
        .iter()
        .filter(|v| v.betrag < Betrag::ZERO && v.buchungstag <= u.buchungstag && !hidden.contains_key(&v.umsatz_id))
        .filter(|v| same(&u.iban, &v.iban) || same(&u.name, &v.name))
    {
        if let Some(p) = payment(ctx, l, v.umsatz_id).await?
            && p.paid - p.before >= u.betrag
        {
            let foreign = in_currency(ctx, v, p.buchung_id).await?;
            let stated = foreign
                .as_ref()
                .is_some_and(|(w, _)| u.original.as_ref().is_some_and(|o| &o.currency == w));
            let (currency, paid_in_currency) = foreign.filter(|_| !stated).unzip();
            out.push(RefundablePayment {
                currency,
                paid_in_currency,
                bank_transaction_id: v.umsatz_id,
                date: v.buchungstag,
                name: v.name.clone(),
                amount: p.paid,
                remainder: p.paid - p.before,
            });
        }
    }
    Ok(out)
}

/// What was paid in a foreign currency: by its conversion, else as the statement names it.
async fn in_currency(ctx: &mut Ctx, paid: &Bankumsatz, buchung: Uuid) -> Result<Option<(String, Betrag)>, Error> {
    let converted: Option<(String, Betrag)> = sqlx::query_as(
        "select u.waehrung, sum(coalesce((z->>'brutto')::numeric, (z->>'netto')::numeric + coalesce((z->>'steuer')::numeric, 0), 0))
         from umrechnung u, jsonb_array_elements(u.betraege) z where u.buchung_id = $1 group by u.waehrung",
    )
    .bind(buchung)
    .fetch_optional(ctx.db())
    .await?;
    Ok(converted
        .or(paid.original.as_ref().map(|o| (o.currency.clone(), o.amount.abs())))
        .filter(|(w, x)| w != "EUR" && *x > Betrag::ZERO))
}

type Row = (
    String,
    String,
    Betrag,
    Option<String>,
    Option<NaiveDate>,
    Option<String>,
    Option<NaiveDate>,
    Option<NaiveDate>,
    Option<Uuid>,
);

/// Books the credit `u` as the refund of the payment `of`; `in_currency` is the amount in the
/// currency of that payment, when the statement does not name it.
pub(crate) async fn book(
    ctx: &mut Ctx,
    l: &Lage,
    u: &Bankumsatz,
    konto: &str,
    of: Option<Uuid>,
    in_currency: Option<Betrag>,
) -> Result<Uuid, Error> {
    if u.betrag <= Betrag::ZERO {
        return Err(validation(
            "a refund is a credit",
            "Eine Erstattung ist eine Gutschrift.",
        ));
    }
    // A payroll line hidden from the caller is refused as one that is no payment (ADR 0040).
    let hidden = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    let p = match of.filter(|id| !hidden.contains_key(id)) {
        Some(of) => payment(ctx, l, of).await?.map(|p| (of, p)),
        None => None,
    };
    let Some((of, p)) = p else {
        check(None, Betrag::ZERO, u.betrag)?;
        return Err(crate::internal("refund without payment"));
    };
    let first = l.umsatz(of)?;
    if first.buchungstag > u.buchungstag {
        return Err(validation(
            "the payment lies after the refund",
            "Die Zahlung liegt nach der Erstattung.",
        ));
    }
    let amount = match self::in_currency(ctx, first, p.buchung_id).await? {
        None => u.betrag,
        Some((w, paid)) => {
            let stated = u.original.as_ref().filter(|o| o.currency == w).map(|o| o.amount.abs());
            let Some(x) = in_currency.or(stated).filter(|x| *x > Betrag::ZERO) else {
                return Err(validation(
                    format!("the payment was {paid} {w}; how much of it is refunded in {w}?"),
                    format!("Gezahlt wurden {paid} {w}. Wie viel davon wird in {w} erstattet?"),
                )
                .next("Give refund_in_currency, the refunded amount in that currency (the whole payment, when all of it is refunded).")
                .next_de("Gib den erstatteten Betrag in dieser Währung an (bei voller Erstattung den ganzen Betrag)."));
            };
            base(p.paid, paid, x)
        }
    };
    check(Some(p.paid), p.before, amount)?;
    let rows: Vec<Row> = sqlx::query_as(
        "select konto, seite, betrag, steuerschluessel, steuerschluessel_ab, rolle, meldedatum, leistung_meldedatum, kostenstelle_id
         from buchungszeile where buchung_id = $1 and konto <> $2 order by pos",
    )
    .bind(p.buchung_id)
    .bind(&p.konto)
    .fetch_all(ctx.db())
    .await?;
    let mut original = vec![];
    for r in rows {
        if let (Some(key), Some(ab)) = (&r.3, r.4) {
            let (_, keys) = regeln::schluessel(ctx, ab).await?;
            if keys.iter().any(|k| &k.schluessel == key && k.vorsteuer_aus_rechnung()) {
                return Err(validation(
                    "the payment carries Vorsteuer from an invoice; its refund needs the corrected invoice or credit note",
                    "Die Zahlung enthält Vorsteuer aus einer Rechnung; die Erstattung braucht die berichtigte Rechnung oder Gutschrift.",
                )
                .next("Capture the credit note as a refund (buchung.record, refund) and link the Bankumsatz to it.")
                .next_de("Erfasse die Gutschrift als Erstattung und ordne ihr den Bankumsatz zu."));
            }
        }
        original.push(Zeile {
            konto: r.0,
            seite: if r.1 == "soll" { Seite::Soll } else { Seite::Haben },
            betrag: r.2,
            steuerschluessel: r.3,
            steuerschluessel_ab: r.4,
            rolle: r.5.as_deref().map(|x| match x {
                "basis" => Rolle::Basis,
                "vorsteuer" => Rolle::Vorsteuer,
                "nicht_abziehbar" => Rolle::NichtAbziehbar,
                "nachsteuer" => Rolle::Nachsteuer,
                _ => Rolle::Steuer,
            }),
            meldedatum: r.6,
            bei_zahlung: false,
            leistung_meldedatum: r.7,
            kostenstelle_id: r.8,
        });
    }
    let mut zeilen = lines(&original, p.paid, p.before, amount, u.buchungstag);
    zeilen.insert(0, crate::ausfall::geld(konto, Seite::Soll, u.betrag));
    let diff = u.betrag - amount;
    if !diff.is_zero() {
        let (k, seite) = if diff > Betrag::ZERO {
            ("4847", Seite::Haben)
        } else {
            ("6881", Seite::Soll)
        };
        let k = zahlung::regel_konto(ctx, u.buchungstag, k).await?;
        zeilen.push(crate::ausfall::geld(&k, seite, diff.abs()));
    }
    let b = betrieb(ctx, None).await?;
    let plan = journal::plan(ctx, b, u.buchungstag, true).await?;
    let mut belege = vec![u.beleg_id];
    belege.extend(p.belege.iter().filter(|x| **x != u.beleg_id));
    let (id, _) = journal::buchen(
        ctx,
        &plan,
        Neu {
            betrieb: b,
            datum: u.buchungstag,
            text: format!("Erstattung {}", u.name.clone().unwrap_or_default())
                .trim()
                .to_string(),
            zeilen,
            belege,
            vorgang: None,
            storno_von: None,
            korrektur_von: None,
            erfassung: Some(json!({ "refund_of": p.buchung_id, "refund_base": amount })),
        },
    )
    .await?;
    zahlung::zahlung_eintragen(
        ctx,
        id,
        id,
        Art::Verbindlichkeit,
        -u.betrag,
        u.buchungstag,
        Weg::Bank,
        konto,
        Some(u.bankkonto_id),
    )
    .await?;
    abgleich::verknuepfen(ctx, u, id, true).await?;
    Ok(id)
}
