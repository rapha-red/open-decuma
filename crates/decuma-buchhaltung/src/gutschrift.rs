//! A received credit note ("Gutschrift"): the correction of an invoice the Mandant received, or a
//! self-billing invoice of a customer over a supply of the Mandant (§ 14 Abs. 2 Satz 5 UStG). kb
//! buchfuehrung/skonto-anzahlung-forderungsausfall.md, "Erhaltene Gutschrift: Rechnungskorrektur
//! oder Gutschrift nach § 14 Abs. 2 Satz 5 UStG", rules 1 to 6; catalog re-eingang-030 to -032,
//! ustva-kor-gutschrift-*. Pure: the reading and the capture call it.

use decuma_commands::{Ctx, Error};
use decuma_core::{Betrag, Uuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::eingang::Felder;

/// Who issued the credit note, as the Mandant's Geschäftspartner know it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issuer {
    Supplier,
    Customer,
    /// Neither, or both roles.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "CreditNoteKind")]
pub enum Kind {
    /// The supplier corrects an invoice to the Mandant (kaufmännische Gutschrift, E-Rechnung type
    /// 381 or 384): the name "Gutschrift" alone brings no § 14c (Abschnitt 14c.1 Abs. 3 Satz 4 UStAE).
    Correction,
    /// The customer bills a supply of the Mandant (type 389): an outgoing invoice of the Mandant.
    SelfBilling,
    /// Issuer and content do not settle it: the person is asked, nothing is booked.
    Unclear,
}

/// Rule 1: the kind from the issuer, the E-Rechnung type code (BT-3) and whether the document
/// refers to an invoice of the Mandant's suppliers (its number, BT-25). A type code that does not
/// fit the issuer, or an issuer of no known role, is unclear.
pub fn classify(issuer: Issuer, type_code: Option<&str>, refers_to_invoice: bool) -> Kind {
    match (issuer, type_code) {
        (Issuer::Supplier, Some("381" | "384")) => Kind::Correction,
        (Issuer::Supplier, None) if refers_to_invoice => Kind::Correction,
        (Issuer::Customer, Some("389")) => Kind::SelfBilling,
        (Issuer::Customer, None) if !refers_to_invoice => Kind::SelfBilling,
        _ => Kind::Unclear,
    }
}

/// The answers of the question when the kind is unclear.
pub const CORRECTS_RECEIVED_INVOICE: &str = "corrects_received_invoice";
pub const BILLS_OWN_SUPPLY: &str = "bills_own_supply";
pub const KIND_QUESTION: (&str, &str) = (
    "Does the document correct an invoice you received, or does it bill a supply of yours?",
    "Korrigiert das Dokument eine Rechnung, die du erhalten hast, oder rechnet es über eine Leistung von dir ab?",
);

/// Rule 3: the part of a correction (gross) that reduces the open rest of the original invoice
/// counts in the period of the correction's date; the part above it concerns paid consideration
/// and counts only when the money comes back or is offset (Abschnitt 17.1 Abs. 2 Satz 3 UStAE).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Split {
    pub now: Betrag,
    pub on_refund: Betrag,
}

pub fn split_at_open_rest(gross: Betrag, open_rest: Betrag) -> Split {
    let now = gross.min(open_rest.max(Betrag::ZERO));
    Split {
        now,
        on_refund: gross - now,
    }
}

/// Rule 2: the tax of a correction amount at the original's rate when the document states none
/// (amount x rate / (100 + rate)).
pub fn tax_of(gross: Betrag, rate: Betrag) -> Betrag {
    crate::regeln::steuer_aus_brutto(gross, rate)
}

/// Rule 5: the answers when a self-billing credit note shows other tax than the Mandant owes.
pub const OBJECT: &str = "object";
pub const DECLARE_EXCESS: &str = "declare_excess";

/// Rule 5: the tax shown against the tax the Mandant owes. None: it fits. Else the answers the
/// person has: object (the document loses the effect of an invoice in the period of the
/// objection, § 14 Abs. 2 Satz 6 UStG) or declare the excess under § 14c Abs. 1 UStG in Kennzahl
/// 69; a Kleinunternehmer is offered only the objection (§ 19 Abs. 1 Satz 2 UStG).
pub fn self_billing_answers(shown: Betrag, owed: Betrag, kleinunternehmer: bool) -> Option<Vec<&'static str>> {
    if shown == owed {
        return None;
    }
    Some(if kleinunternehmer {
        vec![OBJECT]
    } else {
        vec![OBJECT, DECLARE_EXCESS]
    })
}

/// The person's choice on a self-billing credit note that shows more tax than the
/// Mandant owes (`buchung.record` `self_billing_tax`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "SelfBillingTax")]
pub enum Choice {
    /// The Mandant objects: the credit note loses the effect of an invoice (§ 14 Abs. 2 Satz 6
    /// UStG); the supply is booked with the tax owed, nothing in Kennzahl 69.
    Object,
    /// The Mandant keeps it and declares the excess under § 14c Abs. 1 UStG in Kennzahl 69.
    DeclareExcess,
}

/// Rule 5 at the capture of a self-billing credit note: `shown` the tax it shows, `owed` the tax
/// of the capture's lines (zero for a Kleinunternehmer). The excess to declare in Kennzahl 69;
/// zero when nothing exceeds or the person objects. Less tax shown than owed is no § 14c case
/// (the tax owed is booked). Refused while the choice is missing, and for a Kleinunternehmer any
/// choice but the objection (§ 19 Abs. 1 Satz 2 UStG; catalog re-eingang-032, ustva-ku-020).
pub fn excess(shown: Betrag, owed: Betrag, kleinunternehmer: bool, choice: Option<Choice>) -> Result<Betrag, Error> {
    let mehr = shown - owed;
    if mehr <= Betrag::ZERO {
        return Ok(Betrag::ZERO);
    }
    match (choice, kleinunternehmer) {
        (Some(Choice::Object), _) => Ok(Betrag::ZERO),
        (Some(Choice::DeclareExcess), false) => Ok(mehr),
        (_, true) => {
            let (en, de) = KLEINUNTERNEHMER_POINTER;
            Err(crate::validation(
                format!("the credit note shows {shown} tax, which you as a Kleinunternehmer do not owe for the supply: you can object to it"),
                format!("Die Gutschrift weist {} Steuer aus, die du als Kleinunternehmer für die Leistung nicht schuldest: Du kannst ihr widersprechen.", crate::DE.eur(shown)),
            )
            .next(format!("Capture it with self_billing_tax: object and send your objection to the customer; the credit note then loses the effect of an invoice. {en}"))
            .next_de(format!("Erfasse sie mit „widersprechen“ und schick deinen Widerspruch an den Kunden; die Gutschrift verliert dann die Wirkung einer Rechnung. {de}")))
        }
        (None, false) => Err(crate::validation(
            format!("the credit note shows {shown} tax, you owe {owed} for the supply: object to it, or declare the excess of {mehr} (§ 14c Abs. 1 UStG, Kennzahl 69)"),
            format!(
                "Die Gutschrift weist {} Steuer aus, du schuldest für die Leistung {}: Widersprich ihr oder erkläre den Mehrbetrag von {} (§ 14c Abs. 1 UStG, Kennzahl 69).",
                crate::DE.eur(shown),
                crate::DE.eur(owed),
                crate::DE.eur(mehr)
            ),
        )
        .next("Capture it again with self_billing_tax: object (send the objection to the customer; the credit note loses the effect of an invoice in the period of the objection) or declare_excess.")
        .next_de("Erfasse sie erneut mit „widersprechen“ (schick den Widerspruch an den Kunden; die Gutschrift verliert die Wirkung einer Rechnung im Zeitraum des Widerspruchs) oder mit „Mehrbetrag erklären“.")),
    }
}

/// Whether billing by credit note was agreed with `customer` (rule 5, asked once per customer);
/// None while not answered.
pub(crate) async fn agreement(ctx: &mut Ctx, customer: &str) -> Result<Option<bool>, Error> {
    let a: Option<String> = sqlx::query_scalar(
        "select antwort from rueckfrage where art = 'self_billing_agreement' and zustand = 'beantwortet'
            and lower(bezug->>'customer') = lower($1) order by beantwortet_am desc limit 1",
    )
    .bind(customer)
    .fetch_optional(ctx.db())
    .await?;
    Ok(a.map(|a| a == AGREED))
}

/// Rule 5 at `buchung.record` of revenue on `beleg`: the reading of a customer's self-billing
/// credit note (not answered "not agreed"); None for any other Beleg.
pub(crate) async fn self_billing(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<Felder>, Error> {
    let Some(f) = crate::eingang::verlauf(ctx, beleg)
        .await?
        .into_iter()
        .next()
        .map(|d| d.felder)
    else {
        return Ok(None);
    };
    if f.belegart.as_ref().map(|b| b.wert) != Some(crate::eingang::Belegart::CreditNote) {
        return Ok(None);
    }
    let vorgang: Option<Uuid> = sqlx::query_scalar("select vorgang_id from beleg where id = $1")
        .bind(beleg)
        .fetch_one(ctx.db())
        .await?;
    let l = lage(ctx, beleg, vorgang, &f).await?;
    if l.kind != Kind::SelfBilling || agreement(ctx, &l.issuer).await? == Some(false) {
        return Ok(None);
    }
    Ok(Some(f))
}

/// The gross of each capture line of a self-billing credit note: the credit note is the invoice,
/// so the Entgelt is its total less the tax owed at the line's rate (§ 10 Abs. 1 Satz 2 UStG;
/// Abschnitt 14c.1 Abs. 3 and Abs. 9 Satz 1, 2 UStAE; ustva-kor-gutschrift-14-2-002, -005): the
/// lines give the Kategorie and rate, the amounts come from the credit note. One capture line:
/// the document's total; several: the read lines in order (as many as there are).
pub fn gross_per_line(f: &Felder, lines: usize) -> Result<Vec<Betrag>, Error> {
    let w = |x: &Option<crate::eingang::Feld<Betrag>>| x.as_ref().map(|x| x.wert);
    let read: Vec<Option<Betrag>> = f
        .zeilen
        .iter()
        .map(|z| w(&z.brutto).or_else(|| Some(w(&z.netto)? + w(&z.steuer).unwrap_or_default())))
        .collect();
    let total = w(&f.brutto).or_else(|| read.iter().copied().sum());
    match (lines, total) {
        (1, Some(t)) => Ok(vec![t]),
        (n, _) if n == read.len() && read.iter().all(Option::is_some) => Ok(read.into_iter().flatten().collect()),
        _ => Err(crate::validation(
            "a self-billing credit note is booked from its total: one capture line, or one per line of the credit note with its rate",
            "Eine Gutschrift des Kunden wird aus ihrem Gesamtbetrag gebucht: eine Zeile, oder eine je Zeile der Gutschrift mit ihrem Steuersatz.",
        )
        .next("Capture one line with the Kategorie and rate of the supply; the amounts come from the credit note.")
        .next_de("Erfasse eine Zeile mit der Kategorie und dem Steuersatz der Leistung; die Beträge kommen aus der Gutschrift.")),
    }
}

/// Rule 5 after the lines of a self-billing credit note (reading `f`) are derived, `owed` their
/// tax: the excess to book on UST_14C (None: nothing), the hints after an objection or when the
/// credit note shows less than owed (no § 14c case, no question: kb skonto-anzahlung-
/// forderungsausfall.md, Nummer 5, Punkt 5d).
pub(crate) fn excess_at_capture(
    ctx: &mut Ctx,
    f: &Felder,
    owed: Betrag,
    kleinunternehmer: bool,
    choice: Option<Choice>,
) -> Result<Option<Betrag>, Error> {
    let shown = shown_tax(f);
    let mehr = excess(shown, owed, kleinunternehmer, choice)?;
    if choice == Some(Choice::Object) && shown > owed {
        ctx.warn(
            "self_billing_objected",
            "Send your objection to the customer: from its period the credit note no longer counts as an invoice; ask for a corrected credit note or issue an invoice of your own. If the customer later pays another amount, the base changes in that period (§ 17 Abs. 1 UStG).",
            "Schick deinen Widerspruch an den Kunden: Ab seinem Zeitraum gilt die Gutschrift nicht mehr als Rechnung; bitte um eine berichtigte Gutschrift oder stelle selbst eine Rechnung aus. Zahlt der Kunde später einen anderen Betrag, ändert sich die Bemessungsgrundlage in diesem Zeitraum (§ 17 Abs. 1 UStG).",
        );
    }
    if shown < owed && !kleinunternehmer {
        ctx.warn(
            "self_billing_tax_too_low",
            &format!("The credit note shows {shown} tax, you owe {owed}: booked with the tax owed, taken out of its total. Your customer may deduct only the tax shown; you can ask for a corrected credit note."),
            &format!(
                "Die Gutschrift weist {} Steuer aus, du schuldest {}: gebucht mit der geschuldeten Steuer, aus ihrem Gesamtbetrag herausgerechnet. Dein Kunde darf nur die ausgewiesene Steuer abziehen; du kannst eine berichtigte Gutschrift anfordern.",
                crate::DE.eur(shown),
                crate::DE.eur(owed)
            ),
        );
    }
    Ok((mehr > Betrag::ZERO).then_some(mehr))
}

/// The tax a stored reading shows: per line the tax, else gross less net.
pub(crate) fn shown_tax(f: &Felder) -> Betrag {
    let w = |x: &Option<crate::eingang::Feld<Betrag>>| x.as_ref().map(|x| x.wert);
    f.zeilen
        .iter()
        .filter_map(|z| w(&z.steuer).or_else(|| Some(w(&z.brutto)? - w(&z.netto)?)))
        .sum()
}

/// The pointer for a Kleinunternehmer who keeps the tax shown (rule 5, wording neutral).
pub const KLEINUNTERNEHMER_POINTER: (&str, &str) = (
    "If you do not object, how the tax shown is declared depends on your case; Decuma does not decide it. Ask a tax adviser.",
    "Widersprichst du nicht, hängt die Erklärung der ausgewiesenen Steuer von deinem Fall ab; Decuma entscheidet das nicht. Lass dich steuerlich beraten.",
);

/// Rule 5: asked once per customer whether billing by credit note was agreed beforehand; without
/// the agreement the document is no invoice and the Mandant issues one of its own.
pub const AGREEMENT_QUESTION: (&str, &str) = (
    "Was billing by credit note agreed with this customer beforehand?",
    "Abrechnung durch Gutschrift mit diesem Kunden vorher vereinbart?",
);
pub const AGREED: &str = "agreed";
pub const NOT_AGREED: &str = "not_agreed";
pub const NOT_AGREED_NEXT: (&str, &str) = (
    "Without a prior agreement the credit note is no invoice: issue an invoice of your own for the supply.",
    "Ohne vorherige Vereinbarung ist die Gutschrift keine Rechnung: Stelle selbst eine Rechnung über die Leistung aus.",
);

/// A received credit note as `beleg.get` shows it (`credit_note`): its kind, and for a correction
/// the invoice it corrects.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct CreditNoteInfo {
    pub kind: Kind,
    /// The Beleg of the booked invoice it corrects, once found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corrects_beleg_id: Option<Uuid>,
    /// The number of the invoice it refers to, as read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corrects_invoice_number: Option<String>,
}

/// What the books settle about a received credit note (rule 1 and 2).
pub(crate) struct Lage {
    pub kind: Kind,
    /// The booked invoice it corrects: its Beleg and number.
    pub original: Option<(Uuid, i64)>,
    pub issuer: String,
    pub bezug: Option<String>,
}

/// Rule 1: the kind from the issuer's role (a Geschäftspartner's roles, or a booked received
/// invoice of that issuer, which makes it a supplier), the type code and the reference; the
/// person's answer to `credit_note_kind` settles an unclear one. Rule 2: for a correction, the
/// booked invoice of that issuer with the referenced number.
pub(crate) async fn lage(ctx: &mut Ctx, beleg: Uuid, vorgang: Option<Uuid>, f: &Felder) -> Result<Lage, Error> {
    let name = f
        .aussteller
        .as_ref()
        .map(|a| a.wert.trim().to_string())
        .unwrap_or_default();
    let rollen: Vec<Vec<String>> = sqlx::query_scalar(
        "select rollen from geschaeftspartner where archiviert_am is null and lower(name) = lower($1)",
    )
    .bind(&name)
    .fetch_all(ctx.db())
    .await?;
    let hat = |r: &str| rollen.iter().any(|x| x.iter().any(|y| y == r));
    let issuer = match (hat("lieferant"), hat("kunde")) {
        (true, false) => Issuer::Supplier,
        (false, true) => Issuer::Customer,
        (true, true) => Issuer::Unknown,
        (false, false) if !name.is_empty() && booked_invoice_of(ctx, beleg, &name, None).await?.is_some() => {
            Issuer::Supplier
        }
        (false, false) => Issuer::Unknown,
    };
    let bezug = f.corrects_invoice_number.as_ref().map(|x| x.wert.trim().to_string());
    let code = f.invoice_type_code.as_ref().map(|x| x.wert.as_str());
    let antwort: Option<String> = match vorgang {
        Some(v) => {
            sqlx::query_scalar(
                "select antwort from rueckfrage where vorgang_id = $1 and art = 'credit_note_kind' and zustand = 'beantwortet'
                 order by beantwortet_am desc limit 1",
            )
            .bind(v)
            .fetch_optional(ctx.db())
            .await?
        }
        None => None,
    };
    let kind = match antwort.as_deref() {
        Some(CORRECTS_RECEIVED_INVOICE) => Kind::Correction,
        Some(BILLS_OWN_SUPPLY) => Kind::SelfBilling,
        _ => classify(issuer, code, bezug.is_some()),
    };
    let original = match (&bezug, kind) {
        (Some(nr), Kind::Correction) => booked_invoice_of(ctx, beleg, &name, Some(nr)).await?,
        _ => None,
    };
    Ok(Lage {
        kind,
        original,
        issuer: name,
        bezug,
    })
}

/// A booked Beleg of `issuer` other than `beleg` that is no credit note, with number `nr` if given.
async fn booked_invoice_of(
    ctx: &mut Ctx,
    beleg: Uuid,
    issuer: &str,
    nr: Option<&str>,
) -> Result<Option<(Uuid, i64)>, Error> {
    Ok(sqlx::query_as(
        "select b.id, b.nummer from beleg b
           join lateral (select felder from belegdaten x where x.beleg_id = b.id order by erfasst_am desc, nr desc limit 1) x on true
         where b.id <> $1 and lower(x.felder->'aussteller'->>'wert') = lower($2)
           and ($3::text is null or x.felder->'rechnungsnummer'->>'wert' = $3)
           and x.felder->'belegart'->>'wert' is distinct from 'credit_note'
           and exists (select 1 from buchung_beleg z where z.beleg_id = b.id)
         order by b.nummer limit 1",
    )
    .bind(beleg)
    .bind(issuer)
    .bind(nr)
    .fetch_optional(ctx.db())
    .await?)
}

/// `beleg.get` `credit_note`.
pub(crate) async fn info(
    ctx: &mut Ctx,
    beleg: Uuid,
    vorgang: Option<Uuid>,
    f: &Felder,
) -> Result<CreditNoteInfo, Error> {
    let l = lage(ctx, beleg, vorgang, f).await?;
    Ok(CreditNoteInfo {
        kind: l.kind,
        corrects_beleg_id: l.original.map(|o| o.0),
        corrects_invoice_number: l.bezug,
    })
}

/// The current (not reversed) Buchung of a Beleg, not a payment of it.
async fn current_buchung(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<Uuid>, Error> {
    Ok(sqlx::query_scalar(
        "select b.id from buchung_beleg bb join buchung b on b.id = bb.buchung_id
          where bb.beleg_id = $1 and b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id)
            and not exists (select 1 from zahlung z where z.buchung_id = b.id)
          order by b.nummer desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?)
}

/// Rule 3: a booked correction (Buchung `buchung`, `gross` against Verbindlichkeiten `konto`)
/// reduces the open rest of the invoice it corrects, as a Verrechnung on `datum`, up to that rest;
/// above it the paid part waits for the refund. Nothing for another Beleg.
pub(crate) async fn reduce_original(
    ctx: &mut Ctx,
    beleg: Uuid,
    buchung: Uuid,
    gross: Betrag,
    datum: chrono::NaiveDate,
    konto: &str,
) -> Result<(), Error> {
    let Some(f) = crate::eingang::verlauf(ctx, beleg)
        .await?
        .into_iter()
        .next()
        .map(|d| d.felder)
    else {
        return Ok(());
    };
    if f.belegart.as_ref().map(|b| b.wert) != Some(crate::eingang::Belegart::CreditNote) {
        return Ok(());
    }
    let vorgang: Option<Uuid> = sqlx::query_scalar("select vorgang_id from beleg where id = $1")
        .bind(beleg)
        .fetch_one(ctx.db())
        .await?;
    let (Kind::Correction, Some((original, _))) = ({
        let l = lage(ctx, beleg, vorgang, &f).await?;
        (l.kind, l.original)
    }) else {
        return Ok(());
    };
    let Some(posten) = current_buchung(ctx, original).await? else {
        return Ok(());
    };
    let rest = match crate::zahlung::einer(ctx, posten).await {
        Ok(p) => p.rest,
        Err(e) if e.code == decuma_commands::Code::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let betrag = gross.min(rest);
    if betrag <= Betrag::ZERO {
        return Ok(());
    }
    sqlx::query(
        "insert into zahlung (mandant_id, id, buchung_id, posten_id, art, betrag, datum, weg, konto, bankkonto_id, angelegt_am)
         values ($1, $2, $3, $4, 'verbindlichkeit', $5, $6, 'verrechnung', $7, null, $8)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(buchung)
    .bind(posten)
    .bind(betrag)
    .bind(datum)
    .bind(konto)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// The Buchungen (not reversed) that cite a credit note correcting an invoice `buchung` cites: the
/// reduction of its open rest and the refund of what was paid (the Einnahmenüberschussrechnung
/// lowers the cost of an asset by them).
pub async fn corrections_of(ctx: &mut Ctx, buchung: Uuid) -> Result<Vec<Uuid>, Error> {
    Ok(sqlx::query_scalar(
        "select distinct b.id from buchung_beleg o
           join lateral (select felder from belegdaten x where x.beleg_id = o.beleg_id order by erfasst_am desc, nr desc limit 1) i on true
           join beleg c on c.id <> o.beleg_id
           join lateral (select felder from belegdaten x where x.beleg_id = c.id order by erfasst_am desc, nr desc limit 1) k on true
           join buchung_beleg cb on cb.beleg_id = c.id join buchung b on b.id = cb.buchung_id
         where o.buchung_id = $1 and b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id)
           and k.felder->'belegart'->>'wert' = 'credit_note'
           and k.felder->'corrects_invoice_number'->>'wert' = i.felder->'rechnungsnummer'->>'wert'
           and lower(k.felder->'aussteller'->>'wert') = lower(i.felder->'aussteller'->>'wert')",
    )
    .bind(buchung)
    .fetch_all(ctx.db())
    .await?)
}

/// The supplier paid back what a correction took off a paid invoice: the money reopens the invoice
/// (a returned payment), the booked correction closes it again, up to what it did not reduce before.
pub(crate) async fn reduce_after_return(ctx: &mut Ctx, posten: Uuid, datum: chrono::NaiveDate) -> Result<(), Error> {
    for c in corrections_of(ctx, posten).await? {
        let open: Option<(String, Betrag)> = sqlx::query_as(
            "select l.konto, sum(case when l.seite = 'soll' then l.betrag else -l.betrag end)
               - coalesce((select sum(z.betrag) from zahlung z where z.buchung_id = $1), 0)
             from buchungszeile l
             where l.buchung_id = $1 and l.konto in (select x.konto from buchungszeile x
               where x.buchung_id = $2 and x.seite = 'haben' and x.steuerschluessel is null)
             group by l.konto order by 2 desc limit 1",
        )
        .bind(c)
        .bind(posten)
        .fetch_optional(ctx.db())
        .await?;
        let rest = crate::zahlung::einer(ctx, posten).await?.rest;
        let Some((konto, x)) = open.map(|(k, o)| (k, o.min(rest))).filter(|o| o.1 > Betrag::ZERO) else {
            continue;
        };
        sqlx::query(
            "insert into zahlung (mandant_id, id, buchung_id, posten_id, art, betrag, datum, weg, konto, bankkonto_id, angelegt_am)
             values ($1, $2, $3, $4, 'verbindlichkeit', $5, $6, 'verrechnung', $7, null, $8)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(c)
        .bind(posten)
        .bind(x)
        .bind(datum)
        .bind(&konto)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    }
    Ok(())
}

/// Rules 2, 3 and 6: the Vorschlag of a correction whose original is booked. Each line takes the
/// Kategorie and Steuerschlüssel of the original's line of its rate and the amounts of the
/// correction (the tax as shown, else amount x rate / (100 + rate)); booked as a refund
/// (`erstattung`) against Verbindlichkeiten on the correction's date, as far as it reduces the
/// open rest of the original (rule 3). Above the open rest the paid part counts only when the
/// money comes back: one rate is proposed up to the open rest, several rates not. None, with the
/// reason as a warning, when a rate of the correction has no line in the original or nothing of
/// it reduces the open rest.
pub(crate) async fn correction_proposal(
    ctx: &mut Ctx,
    beleg: Uuid,
    original: Uuid,
    f: &Felder,
) -> Result<Option<crate::eingang::Vorschlag>, Error> {
    let Some(datum) = f.belegdatum.as_ref().map(|d| d.wert) else {
        return Ok(None);
    };
    let orig: Option<Value> = sqlx::query_scalar(
        "select felder from belegdaten where beleg_id = $1 order by erfasst_am desc, nr desc limit 1",
    )
    .bind(original)
    .fetch_optional(ctx.db())
    .await?;
    let Some(orig) = orig.and_then(|o| serde_json::from_value::<Felder>(o).ok()) else {
        return Ok(None);
    };
    let Some(buchung) = current_buchung(ctx, original).await? else {
        return Ok(None);
    };
    let keys: Vec<String> = sqlx::query_scalar(
        "select distinct steuerschluessel from buchungszeile where buchung_id = $1 and steuerschluessel is not null",
    )
    .bind(buchung)
    .fetch_all(ctx.db())
    .await?;
    let (_, regeln) = crate::regeln::schluessel(ctx, datum).await?;
    let satz_von = |k: &str| regeln.iter().find(|r| r.schluessel == k).and_then(|r| r.satz);
    let mut zeilen = vec![];
    for z in &f.zeilen {
        let w = |x: &Option<crate::eingang::Feld<Betrag>>| x.as_ref().map(|x| x.wert);
        let Some(rate) = w(&z.steuersatz) else { return Ok(None) };
        let Some(gross) = w(&z.brutto).or_else(|| Some(w(&z.netto)? + w(&z.steuer)?)) else {
            return Ok(None);
        };
        let gleich = |s: Betrag| s.normalize() == rate.normalize();
        let kategorie = orig
            .zeilen
            .iter()
            .find(|o| o.steuersatz.as_ref().is_some_and(|s| gleich(s.wert)))
            .and_then(|o| o.kategorie.as_ref().map(|k| k.wert.clone()));
        let key = keys.iter().find(|k| satz_von(k).is_some_and(gleich)).cloned();
        let ohne = keys.iter().any(|k| k == crate::regeln::VST_KEINE);
        let (Some(kategorie), Some(key)) = (kategorie, key.or_else(|| ohne.then(|| crate::regeln::VST_KEINE.into())))
        else {
            ctx.warn(
                "credit_note_rate_unmatched",
                &format!("The credit note shows the rate {rate} Prozent, which the invoice it corrects does not have: book it by hand with the Konto of that invoice's line."),
                &format!("Die Gutschrift weist den Steuersatz {rate} Prozent aus, den die korrigierte Rechnung nicht hat: Buche sie von Hand mit dem Konto der Zeile dieser Rechnung."),
            );
            return Ok(None);
        };
        zeilen.push((kategorie, key, rate, gross, w(&z.steuer)));
    }
    if zeilen.is_empty() {
        return Ok(None);
    }
    let rest = match crate::zahlung::einer(ctx, buchung).await {
        Ok(p) => p.rest,
        Err(e) if e.code == decuma_commands::Code::NotFound => Betrag::ZERO,
        Err(e) => return Err(e),
    };
    let total = zeilen.iter().fold(Betrag::ZERO, |a, z| a + z.3);
    let split = split_at_open_rest(total, rest);
    if split.now.is_zero() || (split.on_refund > Betrag::ZERO && zeilen.len() > 1) {
        ctx.warn(
            "credit_note_on_refund",
            &format!("Of this credit note {} concerns consideration already paid: it counts only when the money comes back or is offset (Abschnitt 17.1 Abs. 2 Satz 3 UStAE); book that part with the refund.", split.on_refund),
            &format!("Von dieser Gutschrift betreffen {} schon gezahltes Entgelt: Das zählt erst, wenn das Geld zurückkommt oder verrechnet wird (Abschnitt 17.1 Abs. 2 Satz 3 UStAE); buche diesen Teil mit der Rückzahlung.", crate::DE.eur(split.on_refund)),
        );
        return Ok(None);
    }
    if split.on_refund > Betrag::ZERO {
        ctx.warn(
            "credit_note_on_refund",
            &format!("The proposal books {} that reduce the open rest of the invoice; the rest of {} counts only when the money comes back or is offset (Abschnitt 17.1 Abs. 2 Satz 3 UStAE).", split.now, split.on_refund),
            &format!("Der Vorschlag bucht {}, die den offenen Rest der Rechnung mindern; die übrigen {} zählen erst, wenn das Geld zurückkommt oder verrechnet wird (Abschnitt 17.1 Abs. 2 Satz 3 UStAE).", crate::DE.eur(split.now), crate::DE.eur(split.on_refund)),
        );
    }
    let feld = |wert| {
        Some(crate::eingang::Feld {
            wert,
            zustand: crate::eingang::Zustand::Gelesen,
        })
    };
    let g = Felder {
        belegart: None,
        brutto: feld(split.now),
        zeilen: zeilen
            .iter()
            .map(|z| crate::eingang::ZeileFelder {
                kategorie: Some(crate::eingang::Feld {
                    wert: z.0.clone(),
                    zustand: crate::eingang::Zustand::Gelesen,
                }),
                ..Default::default()
            })
            .collect(),
        ..f.clone()
    };
    let Some(mut vs) = crate::eingang::vorschlag_aus(beleg, &g) else {
        return Ok(None);
    };
    vs.erfassung.belegdaten.belegart = Some(crate::eingang::Belegart::CreditNote);
    // The Belegdaten keep the gross of the document; the lines book the part.
    vs.erfassung.belegdaten.brutto = f.brutto.as_ref().map(|b| b.wert).or(Some(total));
    vs.erfassung.belegdaten.zeilen = zeilen
        .into_iter()
        .map(|(kategorie, key, rate, gross, steuer)| {
            let ohne = key == crate::regeln::VST_KEINE;
            let gross = if split.on_refund > Betrag::ZERO {
                split.now
            } else {
                gross
            };
            let steuer = if split.on_refund > Betrag::ZERO { None } else { steuer };
            crate::erfassung::ZeileErfassung {
                kategorie: Some(kategorie),
                brutto: Some(gross),
                steuersatz: (!ohne).then_some(rate),
                steuer: (!ohne).then(|| steuer.unwrap_or_else(|| tax_of(gross, rate))),
                steuerschluessel: Some(key),
                ..Default::default()
            }
        })
        .collect();
    vs.erfassung.erstattung = true;
    vs.erfassung.refunded_on = Some(datum);
    vs.erfassung.bezahlt = Some(crate::erfassung::Bezahlt::NochOffen);
    Ok(Some(vs))
}

/// The excess declared from a self-billing credit note (`buchung.record` with
/// `self_billing_tax: declare_excess`) by Buchung `buchung`: its amount, the day it counts and the
/// revenue Konto that carries the line without key. None for any other Buchung.
async fn declared_excess(ctx: &mut Ctx, buchung: Uuid) -> Result<Option<(Betrag, chrono::NaiveDate, String)>, Error> {
    let row: Option<(Betrag, Option<chrono::NaiveDate>, String)> = sqlx::query_as(
        "select z.betrag, z.meldedatum, (select y.konto from buchungszeile y where y.buchung_id = b.id
                and y.steuerschluessel is null and y.seite = 'soll' and y.betrag = z.betrag limit 1)
           from buchung b join buchungszeile z on z.buchung_id = b.id
          where b.id = $1 and b.storno_von is null and b.erfassung->>'self_billing_tax' = 'declare_excess'
            and z.steuerschluessel = 'UST_14C' and z.seite = 'haben' limit 1",
    )
    .bind(buchung)
    .fetch_optional(ctx.db())
    .await?;
    Ok(row.and_then(|(b, d, k)| Some((b, d?, k))))
}

/// The Storno of a Buchung that declared an excess from a self-billing credit note, after the
/// Voranmeldungszeitraum of that excess: refused, an objection reduces Kennzahl 69 in the period it
/// reaches the customer, never back in the credit note's period (Abschnitt 14.3 Abs. 4 Satz 7, 8
/// UStAE; § 18 Abs. 1 Satz 3, Abs. 2 UStG; kb skonto-anzahlung-forderungsausfall.md, Nummer 5,
/// Punkt 5c; catalog ustva-kor-gutschrift-14-2-009).
pub(crate) async fn storno_guard(ctx: &mut Ctx, buchung: Uuid) -> Result<(), Error> {
    let Some((_, tag, _)) = declared_excess(ctx, buchung).await? else {
        return Ok(());
    };
    let heute = ctx.heute();
    let vaz = crate::rechnungsbesitz::vaz(ctx, tag).await?;
    if !excess_storno_blocked(&vaz, tag, heute) {
        return Ok(());
    }
    Err(Error::new(
        decuma_commands::Code::Conflict,
        "this Buchung declared the excess of a self-billing credit note in an earlier period; a Storno would take it back there",
    )
    .de("Diese Buchung hat den Mehrbetrag einer Gutschrift deines Kunden in einem früheren Zeitraum erklärt; ein Storno nähme ihn dort zurück.")
    .next("If you object to the credit note, record the objection with credit_note.record_objection: Kennzahl 69 is reduced in the period it reaches the customer.")
    .next_de("Widersprichst du der Gutschrift, erfasse den Widerspruch: Kennzahl 69 sinkt im Zeitraum, in dem er dem Kunden zugeht."))
}

/// Whether `heute` lies after the Voranmeldungszeitraum (`vaz`: monat, quartal, befreit) of the
/// excess declared on `tag` (storno_guard).
pub fn excess_storno_blocked(vaz: &str, tag: chrono::NaiveDate, heute: chrono::NaiveDate) -> bool {
    use crate::rechnungsbesitz::kennung;
    heute > tag && kennung(vaz, heute) != kennung(vaz, tag)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ObjectionPayload {
    /// The Buchung of the credit note that declared the excess.
    pub buchung_id: Uuid,
    /// The day the objection reached the customer.
    pub reached_customer_on: chrono::NaiveDate,
    /// What the customer owes after the objection: the credit note's total when it stays, or the
    /// lower total once it is reduced to the agreed Entgelt and the legal tax. Required: without it
    /// the Command is refused with this question.
    #[serde(default)]
    pub total_after_objection: Option<Betrag>,
    /// The day the customer was repaid the difference, when the total is reduced and the customer
    /// had paid more than the reduced total. A bank movement of that day and amount, already
    /// imported and not assigned, is matched to the Buchung.
    #[serde(default)]
    pub excess_repaid_on: Option<chrono::NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ObjectionRecorded {
    /// The Buchung that reduces Kennzahl 69.
    pub buchung_id: Uuid,
    /// The day the reduction counts.
    pub date: chrono::NaiveDate,
    /// The reduction of Kennzahl 69.
    pub amount: Betrag,
    /// The reduction of the Entgelt of the supply (§ 17 Abs. 1 UStG); zero when the total stays.
    /// Under Istversteuerung and not yet paid it reduces the open item only, no Kennzahl.
    pub base_reduction: Betrag,
    /// The reduction of the tax on the supply, as `base_reduction`.
    pub tax_reduction: Betrag,
    /// The bank movement of the repayment, already imported, that was matched to the Buchung.
    pub bank_transaction_id: Option<Uuid>,
}

/// Whether the objection reached the customer in a later Voranmeldungszeitraum (`vaz`) than the
/// repayment: Kennzahl 69 falls with the receipt, Entgelt and tax with the repayment, so one Buchung
/// cannot carry both (kb Nummer 5, Punkt 5c, sofort bezahlte Gutschrift; op-gutschrift-006).
pub fn received_after_repayment_period(vaz: &str, received: chrono::NaiveDate, repaid: chrono::NaiveDate) -> bool {
    use crate::rechnungsbesitz::kennung;
    received > repaid && kennung(vaz, received) != kennung(vaz, repaid)
}

/// The day the net payments (date, amount; in order) last fell from above `after` to it or below:
/// the customer had paid more than the reduced total and was repaid that day.
pub fn repaid_on(payments: &[(chrono::NaiveDate, Betrag)], after: Betrag) -> Option<chrono::NaiveDate> {
    let mut sum = Betrag::ZERO;
    let mut day = None;
    for (d, b) in payments {
        let above = sum > after;
        sum += *b;
        if above && sum <= after {
            day = Some(*d);
        }
    }
    day
}

/// The tax a reduced total takes off „Umsatzsteuer nicht fällig“ under Istversteuerung while the
/// customer has paid `paid` (at most the new total `after`, whose legal tax is `tax_after`): what is
/// left there is the tax the rest of the new total makes due when it is paid (zahlung::ist_anteile).
/// `tax` is the credit note's, `moved` what its payments made due. Nothing paid: tax - tax_after.
pub fn not_due_reduction(tax: Betrag, moved: Betrag, tax_after: Betrag, paid: Betrag, after: Betrag) -> Betrag {
    tax - moved - (tax_after - crate::zahlung::faellig(tax_after, paid, after))
}

/// A credit note whose open item an objection reduced: the Buchung of the objection, what the
/// customer owes since and the legal tax out of it (zahlung::ist_anteile).
pub(crate) async fn reduced_item(ctx: &mut Ctx, posten: Uuid) -> Result<Option<(Uuid, Betrag, Betrag)>, Error> {
    Ok(sqlx::query_as(
        "select b.id, (b.erfassung->>'total_after_objection')::numeric, (b.erfassung->>'tax_after_objection')::numeric
           from buchung b join zahlung z on z.buchung_id = b.id and z.posten_id = $1
          where b.erfassung->>'objection_of' = $1::text and b.erfassung ? 'tax_after_objection' and b.storno_von is null
            and not exists (select 1 from buchung s where s.storno_von = b.id) limit 1",
    )
    .bind(posten)
    .fetch_optional(ctx.db())
    .await?)
}

fn by_hand() -> Error {
    Error::new(
        decuma_commands::Code::NeedsHuman,
        "Decuma does not book the reduction of this credit note itself",
    )
    .de("Die Minderung dieser Gutschrift bucht Decuma nicht selbst.")
    .next("Book the reduction of Kennzahl 69 and of the supply by hand (buchung.post).")
    .next_de("Buche die Minderung der Kennzahl 69 und des Umsatzes von Hand.")
}

/// What a reduced total changes on the supply (§ 17 Abs. 1 Satz 1 UStG; kb skonto-anzahlung-
/// forderungsausfall.md, Nummer 5, Punkt 5c): the legal tax out of the new total at the rate, the
/// rest Entgelt; the reductions of Entgelt and tax against the credit note's (catalog
/// ustva-kor-gutschrift-14-2-006: 1.070,00 at 7 percent against 1.112,15 / 77,85 -> 112,15 / 7,85).
/// Unchanged total: nothing. Above the total: refused.
pub fn objection_reduction(
    total: Betrag,
    after: Betrag,
    entgelt: Betrag,
    steuer: Betrag,
    rate: Betrag,
) -> Result<(Betrag, Betrag), Error> {
    if after > total {
        return Err(crate::validation(
            format!("the total after the objection ({after}) is above the credit note's total ({total})"),
            format!(
                "Der Betrag nach dem Widerspruch ({}) liegt über dem Gesamtbetrag der Gutschrift ({}).",
                crate::DE.eur(after),
                crate::DE.eur(total)
            ),
        )
        .next("Give what the customer owes after the objection: the credit note's total, or the reduced total.")
        .next_de("Gib an, was dein Kunde nach dem Widerspruch schuldet: den Gesamtbetrag der Gutschrift oder den herabgesetzten Betrag."));
    }
    if after == total {
        return Ok((Betrag::ZERO, Betrag::ZERO));
    }
    let tax = tax_of(after, rate);
    Ok((entgelt - (after - tax), steuer - tax))
}

/// The objection to a self-billing credit note whose excess was declared (§ 14 Abs. 2 Satz 6, § 17
/// Abs. 1 UStG; Abschnitt 14.3 Abs. 4 Satz 7, 8, 14c.1 Abs. 5, 17.1 Abs. 10 UStAE; kb skonto-
/// anzahlung-forderungsausfall.md, Nummer 5, Punkt 5c; catalog ustva-kor-gutschrift-14-2-004, -006
/// to -008, -010 to -013, op-gutschrift-002 to -006). What the customer owes afterwards decides: the
/// total stays -> Kennzahl 69 reduced in the period the objection reached the customer, paid or not;
/// reduced -> Kennzahl 69 and the base and tax of the supply reduced in that period, or, when the
/// customer had paid the credit note in full, on the day the difference was repaid, against the
/// money Konto (refused when it was received in a later period). Under Istversteuerung nothing of
/// an amount not yet paid was declared: the reduction only lowers the open item and its tax not due.
pub struct ObjectionRecord;

impl decuma_commands::Command for ObjectionRecord {
    const NAME: &'static str = "credit_note.record_objection";
    const DESCRIPTION: &'static str = "Object (widersprechen, Widerspruch) to a credit note your customer issued for your supply (Gutschrift, self-billing) that shows more tax than you owe, after you captured it with self_billing_tax declare_excess: records the objection to the excess tax declared in Kennzahl 69 (§ 14 Abs. 2 Satz 6, § 14c Abs. 1, § 17 UStG) with the day it reached the customer, what the customer owes afterwards (total_after_objection), and the day the difference was repaid if the total is reduced and the customer had paid more. Kennzahl 69 is reduced; a reduced total also reduces the base and tax of the supply (under Istversteuerung and not yet paid: the open item only). The Buchung of the credit note stays.";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    type Payload = ObjectionPayload;
    type Output = ObjectionRecorded;
    async fn handle(p: ObjectionPayload, ctx: &mut Ctx) -> Result<ObjectionRecorded, Error> {
        use crate::journal::{Rolle, Seite, Zeile};
        let Some((mehr, erklaert, erloes)) = declared_excess(ctx, p.buchung_id).await? else {
            return Err(crate::validation(
                "this Buchung declared no excess of a self-billing credit note",
                "Diese Buchung hat keinen Mehrbetrag einer Gutschrift deines Kunden erklärt.",
            )
            .next("Name the Buchung of the credit note captured with self_billing_tax declare_excess.")
            .next_de("Nenne die Buchung der Gutschrift, mit der du den Mehrbetrag erklärt hast."));
        };
        let Some(after) = p.total_after_objection else {
            return Err(crate::validation(
                "what does the customer owe after the objection: the credit note's total, or a reduced total?",
                "Was schuldet dein Kunde nach dem Widerspruch: den Gesamtbetrag der Gutschrift oder einen herabgesetzten Betrag?",
            )
            .next("Give total_after_objection: the credit note's total if it stays, else the reduced total.")
            .next_de("Gib den Betrag nach dem Widerspruch an: den Gesamtbetrag der Gutschrift, wenn er bleibt, sonst den herabgesetzten Betrag."));
        };
        let schon: bool = sqlx::query_scalar(
            "select exists(select 1 from buchung where erfassung->>'objection_of' = $1::text and storno_von is null
               and not exists (select 1 from buchung s where s.storno_von = buchung.id))",
        )
        .bind(p.buchung_id)
        .fetch_one(ctx.db())
        .await?;
        if schon {
            return Err(
                Error::new(decuma_commands::Code::Conflict, "the objection is recorded already")
                    .de("Der Widerspruch ist schon erfasst."),
            );
        }
        if p.reached_customer_on < erklaert {
            return Err(crate::validation(
                "the objection cannot reach the customer before the credit note was issued",
                "Der Widerspruch kann den Kunden nicht vor der Ausstellung der Gutschrift erreichen.",
            ));
        }
        let (betrieb, beleg): (Uuid, Option<Uuid>) = sqlx::query_as(
            "select b.betrieb_id, (select beleg_id from buchung_beleg where buchung_id = b.id limit 1) from buchung b where b.id = $1",
        )
        .bind(p.buchung_id)
        .fetch_one(ctx.db())
        .await?;
        // The money side of the credit note (Forderung, or Bank when paid at once): its total.
        let (geld, total): (String, Betrag) = sqlx::query_as(
            "select konto, betrag from buchungszeile where buchung_id = $1 and seite = 'soll'
               and steuerschluessel is null and konto <> $2 order by betrag desc limit 1",
        )
        .bind(p.buchung_id)
        .bind(&erloes)
        .fetch_one(ctx.db())
        .await?;
        // The supply's base and tax per key, with its Soll deciding day and Konto.
        type Teil = (String, String, Betrag, Option<chrono::NaiveDate>, Option<String>);
        let basis: Vec<Teil> = sqlx::query_as(
            "select steuerschluessel, rolle, sum(betrag), min(coalesce(leistung_meldedatum, meldedatum)), min(konto)
               from buchungszeile where buchung_id = $1 and seite = 'haben'
               and steuerschluessel is not null and steuerschluessel <> 'UST_14C' and rolle in ('basis', 'steuer')
             group by 1, 2",
        )
        .bind(p.buchung_id)
        .fetch_all(ctx.db())
        .await?;
        let posten = match crate::zahlung::einer(ctx, p.buchung_id).await {
            Ok(x) => Some(x),
            Err(e) if e.code == decuma_commands::Code::NotFound => None,
            Err(e) => return Err(e),
        };
        objection_reduction(total, after, Betrag::ZERO, Betrag::ZERO, Betrag::ZERO)?;
        let reduced = after < total;
        let gezahlt = posten.as_ref().map_or(total, |x| x.gezahlt);
        // Paid at once there is no open item: paid in full.
        let bezahlt = reduced && gezahlt > after;
        // The one rate of the supply: (key, Soll deciding day, Istversteuerung, reductions, tax after).
        let mut supply = None;
        if reduced {
            let mut keys: Vec<&str> = basis.iter().map(|b| b.0.as_str()).collect();
            keys.sort();
            keys.dedup();
            let [k] = keys[..] else {
                // No split of the total by the product (ustva-kor-gutschrift-14-2-013).
                return Err(by_hand()
                    .next("Determine what the customer owes after the objection for the supplies of each rate, take the legal tax out of each amount, and book the reduction of Kennzahl 69 and of the supply by hand per rate (buchung.post).")
                    .next_de("Stell fest, was dein Kunde nach dem Widerspruch für die Leistungen jedes Steuersatzes schuldet, rechne die gesetzliche Steuer je Satz heraus und buche die Minderung der Kennzahl 69 und des Umsatzes je Satz von Hand."));
            };
            let plan = crate::journal::plan(ctx, betrieb, p.reached_customer_on, true).await?;
            let Some(rate) = plan.regel(k)?.satz else {
                return Err(by_hand());
            };
            let teil = |rolle: &str| basis.iter().filter(|b| b.1 == rolle).map(|b| b.2).sum::<Betrag>();
            let leistung = basis
                .iter()
                .find_map(|b| b.3)
                .ok_or_else(|| crate::internal("credit note without deciding day"))?;
            let ist = crate::regeln::status(ctx, leistung).await?.ist;
            let senkung = objection_reduction(total, after, teil("basis"), teil("steuer"), rate)?;
            supply = Some((k.to_string(), leistung, ist, senkung, tax_of(after, rate)));
        }
        // Paid above the new total but not in full: the repaid part falls with the repayment, the
        // rest with the receipt (kb 5c, "Zum Teil gezahlt"); one Buchung cannot carry it.
        if bezahlt && gezahlt != total {
            return Err(Error::new(
                decuma_commands::Code::NeedsHuman,
                "the customer never paid one part of the difference and gets the other part back; the two parts can count in different periods, so Decuma does not book this reduction",
            )
            .de("Dein Kunde hat einen Teil des Unterschieds nie gezahlt, den anderen Teil bekommt er zurück; beide Teile können in verschiedenen Zeiträumen zählen. Diese Minderung bucht Decuma nicht.")
            .next("Book the reduction by hand per period (buchung.post): the part never paid with the receipt of the objection, the repaid part with the repayment.")
            .next_de("Buche die Minderung je Zeitraum von Hand: den nie gezahlten Teil mit dem Zugang des Widerspruchs, den zurückgezahlten mit der Rückzahlung."));
        }
        let zurueck = match (bezahlt, p.excess_repaid_on) {
            (true, None) => {
                let diff = total - after;
                return Err(Error::new(
                    decuma_commands::Code::Conflict,
                    format!("the customer paid more than the reduced total; the reduction counts once {diff} is repaid"),
                )
                .de(format!(
                    "Dein Kunde hat mehr als den herabgesetzten Betrag bezahlt; die Minderung zählt erst, wenn {} zurückgezahlt sind.",
                    crate::DE.eur(diff)
                ))
                .next("Repay the difference to the customer, then record the objection with excess_repaid_on.")
                .next_de("Zahl den Unterschied an deinen Kunden zurück und erfasse den Widerspruch dann mit dem Tag der Rückzahlung."));
            }
            (true, r) => r,
            // Repaid already as a returned payment of the open item.
            (false, _) if reduced => posten.as_ref().and_then(|x| {
                let z: Vec<_> = x
                    .zahlungen
                    .iter()
                    .filter(|z| !z.storniert)
                    .map(|z| (z.datum, z.betrag))
                    .collect();
                repaid_on(&z, after)
            }),
            _ => None,
        };
        if zurueck.is_some_and(|r| r < erklaert) {
            return Err(crate::validation(
                "the difference cannot be repaid before the credit note was issued",
                "Der Unterschied kann nicht vor der Ausstellung der Gutschrift zurückgezahlt sein.",
            ));
        }
        if let Some(r) = zurueck {
            let vaz = crate::rechnungsbesitz::vaz(ctx, p.reached_customer_on).await?;
            if received_after_repayment_period(&vaz, p.reached_customer_on, r) {
                return Err(Error::new(
                    decuma_commands::Code::NeedsHuman,
                    "the objection reached the customer in a later period than the repayment; Decuma does not book this reduction itself",
                )
                .de("Der Widerspruch ist deinem Kunden in einem späteren Voranmeldungszeitraum zugegangen, als der Unterschied zurückgezahlt wurde; diese Minderung bucht Decuma nicht selbst.")
                .next("Book the reduction by hand (buchung.post).")
                .next_de("Buche die Minderung von Hand."));
            }
        }
        // One Buchung on the repayment day when the customer had paid the credit note; a return
        // recorded earlier in the same period counts with the receipt.
        let tag = match zurueck {
            Some(r) if bezahlt => r,
            Some(r) => r.max(p.reached_customer_on),
            None => p.reached_customer_on,
        };
        // The repayment goes out of the money Konto the credit note was paid on.
        let geld = match posten.as_ref().filter(|_| bezahlt) {
            None => geld,
            Some(x) => sqlx::query_scalar(
                "select konto from zahlung where posten_id = $1 and buchung_id = any($2) and weg in ('bank', 'bar') and betrag > 0
                  order by datum desc, angelegt_am desc limit 1",
            )
            .bind(x.posten_id)
            .bind(x.zahlungen.iter().filter(|z| !z.storniert).map(|z| z.buchung_id).collect::<Vec<_>>())
            .fetch_optional(ctx.db())
            .await?
            .ok_or_else(by_hand)?,
        };
        let plan = crate::journal::plan(ctx, betrieb, tag, true).await?;
        let konto_von = |k: &str| -> Result<String, Error> {
            plan.regel(k)?
                .konto_steuer
                .clone()
                .ok_or_else(|| crate::internal("key without tax Konto"))
        };
        let z = |konto: String, seite, betrag, key: Option<&str>, rolle, meldedatum| Zeile {
            konto,
            seite,
            betrag,
            steuerschluessel: key.map(Into::into),
            steuerschluessel_ab: key.map(|_| plan.schluessel_ab),
            rolle,
            meldedatum,
            bei_zahlung: false,
            leistung_meldedatum: None,
            kostenstelle_id: None,
        };
        // § 14c USt an Erlöse: the excess leaves Kennzahl 69 and the line without key that kept it
        // off the Erlös Konto is reversed (op-gutschrift-002).
        let mut zeilen = vec![
            z(
                konto_von("UST_14C")?,
                Seite::Soll,
                mehr,
                Some("UST_14C"),
                Some(Rolle::Steuer),
                Some(tag),
            ),
            z(erloes.clone(), Seite::Haben, mehr, None, None, None),
        ];
        // A reduced total: Entgelt and tax of the supply against the Forderung (op-gutschrift-003),
        // or the money Konto of the repayment (op-gutschrift-004).
        let mut senkung = (Betrag::ZERO, Betrag::ZERO);
        let mut erfassung = serde_json::json!({ "objection_of": p.buchung_id });
        if let Some((k, leistung, ist, s, tax_after)) = &supply {
            senkung = *s;
            erfassung["total_after_objection"] = serde_json::json!(after);
            erfassung["tax_after_objection"] = serde_json::json!(tax_after);
            // Not yet paid under Ist: no Meldedatum, the tax stays off „nicht fällig“.
            let offen = *ist && !bezahlt;
            let konto =
                if offen {
                    let op = posten
                        .as_ref()
                        .ok_or_else(|| crate::internal("unpaid credit note without open item"))?;
                    let steuer = basis
                        .iter()
                        .find(|b| b.1 == "steuer")
                        .ok_or_else(|| crate::internal("credit note without tax"))?;
                    let moved: Betrag = sqlx::query_scalar(
                    "select coalesce(sum(case when seite = 'haben' then betrag else -betrag end), 0) from buchungszeile
                      where buchung_id = any($1) and bei_zahlung and rolle = 'steuer' and steuerschluessel = $2",
                )
                .bind(op.zahlungen.iter().filter(|z| !z.storniert).map(|z| z.buchung_id).collect::<Vec<_>>())
                .bind(k)
                .fetch_one(ctx.db())
                .await?;
                    senkung.1 = not_due_reduction(steuer.2, moved, *tax_after, op.gezahlt, after);
                    senkung.0 = total - after - senkung.1;
                    steuer.4.clone().unwrap_or_default()
                } else {
                    konto_von(k)?
                };
            for (konto, betrag, rolle) in [
                (erloes.clone(), senkung.0, Rolle::Basis),
                (konto, senkung.1, Rolle::Steuer),
            ] {
                if betrag > Betrag::ZERO {
                    zeilen.push(Zeile {
                        bei_zahlung: *ist && bezahlt,
                        leistung_meldedatum: Some(*leistung),
                        ..z(
                            konto,
                            Seite::Soll,
                            betrag,
                            Some(k.as_str()),
                            Some(rolle),
                            (!offen).then_some(tag),
                        )
                    });
                }
            }
            zeilen.push(z(geld.clone(), Seite::Haben, senkung.0 + senkung.1, None, None, None));
        }
        let (id, _) = crate::journal::buchen(
            ctx,
            &plan,
            crate::journal::Neu {
                betrieb,
                datum: tag,
                text: format!(
                    "§ 14 Abs. 2 Satz 6 UStG: Widerspruch gegen die Gutschrift, zugegangen am {}",
                    crate::DE.tag(p.reached_customer_on)
                ),
                zeilen,
                belege: beleg.into_iter().collect(),
                vorgang: None,
                storno_von: None,
                korrektur_von: None,
                erfassung: Some(erfassung),
            },
        )
        .await?;
        // The reduction settles the Forderung like a Verrechnung (gutschrift::reduce_original); no
        // receipt of money (zahlung::ist_anteile leaves it out).
        if let (Some(op), true, false) = (&posten, reduced, bezahlt) {
            sqlx::query(
                "insert into zahlung (mandant_id, id, buchung_id, posten_id, art, betrag, datum, weg, konto, bankkonto_id, angelegt_am)
                 values ($1, $2, $3, $4, 'forderung', $5, $6, 'verrechnung', $7, null, $8)",
            )
            .bind(ctx.target.id())
            .bind(Uuid::new_v4())
            .bind(id)
            .bind(op.posten_id)
            .bind(senkung.0 + senkung.1)
            .bind(tag)
            .bind(&geld)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
        // The repayment imported before is this Buchung, never a second one (GoBD Rz. 41).
        let mut bank_transaction_id = None;
        if bezahlt {
            let konten: Vec<Uuid> = sqlx::query_scalar("select id from bankkonto where konto = $1")
                .bind(&geld)
                .fetch_all(ctx.db())
                .await?;
            let diff = total - after;
            let passt: Vec<Uuid> = crate::abgleich::offene(ctx)
                .await?
                .iter()
                .filter(|u| u.betrag == -diff && u.buchungstag == tag && konten.contains(&u.bankkonto_id))
                .map(|u| u.umsatz_id)
                .collect();
            if let [u] = passt[..] {
                crate::abgleich::an_buchung(ctx, u, id).await?;
                bank_transaction_id = Some(u);
            }
        }
        Ok(ObjectionRecorded {
            buchung_id: id,
            date: tag,
            amount: mehr,
            base_reduction: senkung.0,
            tax_reduction: senkung.1,
            bank_transaction_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> Betrag {
        s.parse().unwrap()
    }

    #[test]
    fn kind_split_and_answers() {
        // re-eingang-030: supplier with the number of a recorded invoice; customer with 389; neither.
        assert_eq!(classify(Issuer::Supplier, None, true), Kind::Correction);
        assert_eq!(classify(Issuer::Customer, Some("389"), false), Kind::SelfBilling);
        assert_eq!(classify(Issuer::Unknown, None, false), Kind::Unclear);
        assert_eq!(classify(Issuer::Supplier, Some("389"), false), Kind::Unclear);
        // The example of the kb: 357.00 against an open rest of 238.00, the rest at the refund.
        let s = split_at_open_rest(b("357.00"), b("238.00"));
        assert_eq!((s.now, s.on_refund), (b("238.00"), b("119.00")));
        assert_eq!(
            (tax_of(s.now, b("19")), tax_of(s.on_refund, b("19"))),
            (b("38.00"), b("19.00"))
        );
        assert_eq!(split_at_open_rest(b("119.00"), b("0.00")).now, b("0.00"));
        // re-eingang-032: 190.00 shown on a 7 percent supply of 1000.00.
        assert_eq!(
            self_billing_answers(b("190.00"), b("70.00"), false),
            Some(vec![OBJECT, DECLARE_EXCESS])
        );
        assert_eq!(self_billing_answers(b("190.00"), b("0.00"), true), Some(vec![OBJECT]));
        assert_eq!(self_billing_answers(b("70.00"), b("70.00"), false), None);
        // The capture: refused without a choice, the excess declared, a Kleinunternehmer only objects.
        assert!(excess(b("190.00"), b("70.00"), false, None).is_err());
        assert_eq!(
            excess(b("190.00"), b("70.00"), false, Some(Choice::DeclareExcess)).unwrap(),
            b("120.00")
        );
        assert_eq!(
            excess(b("190.00"), b("70.00"), false, Some(Choice::Object)).unwrap(),
            b("0")
        );
        assert!(excess(b("190.00"), b("0"), true, Some(Choice::DeclareExcess)).is_err());
        assert_eq!(excess(b("190.00"), b("0"), true, Some(Choice::Object)).unwrap(), b("0"));
        assert_eq!(excess(b("70.00"), b("190.00"), false, None).unwrap(), b("0"));
        // The objection (ustva-kor-gutschrift-14-2-004, -006): unchanged total, reduced, above.
        let r = |after| objection_reduction(b("1190.00"), b(after), b("1112.15"), b("77.85"), b("7"));
        assert_eq!(r("1190.00").unwrap(), (b("0"), b("0")));
        assert_eq!(r("1070.00").unwrap(), (b("112.15"), b("7.85")));
        assert!(r("1200.00").is_err());
        // Ist (-010): nothing paid, the whole difference of the tax; 500.00 paid (32.71 due): the rest
        // of 570.00 keeps 37.29 not due.
        assert_eq!(
            not_due_reduction(b("77.85"), b("0"), b("70.00"), b("0"), b("1070")),
            b("7.85")
        );
        assert_eq!(
            not_due_reduction(b("77.85"), b("32.71"), b("70.00"), b("500"), b("1070")),
            b("7.85")
        );
        // The Storno block follows the Voranmeldungszeitraum (-009): a quarterly filer in March not yet.
        let d = |x: &str| x.parse::<chrono::NaiveDate>().unwrap();
        assert!(!excess_storno_blocked("quartal", d("2026-01-15"), d("2026-03-20")));
        assert!(excess_storno_blocked("quartal", d("2026-01-15"), d("2026-04-08")));
        assert!(excess_storno_blocked("monat", d("2026-01-15"), d("2026-02-01")));
        // The repayment day and the receipt (op-gutschrift-004, -006).
        assert!(!received_after_repayment_period(
            "monat",
            d("2026-06-15"),
            d("2026-08-10")
        ));
        assert!(received_after_repayment_period(
            "monat",
            d("2026-09-15"),
            d("2026-08-10")
        ));
        assert!(!received_after_repayment_period(
            "quartal",
            d("2026-09-15"),
            d("2026-08-10")
        ));
        let z = [(d("2026-03-03"), b("1190")), (d("2026-08-10"), b("-120"))];
        assert_eq!(repaid_on(&z, b("1070")), Some(d("2026-08-10")));
        assert_eq!(repaid_on(&z[..1], b("1070")), None);
    }
}
