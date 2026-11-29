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

/// Rule 5: the person's choice on a self-billing credit note that shows more tax than the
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

/// Rule 5 at `buchung.record` of revenue on `beleg`: when it is a customer's self-billing credit
/// note (not answered "not agreed"), the excess over `owed` to book on UST_14C (None: nothing to
/// book). After an objection the supply is booked with the tax owed and the person is told to
/// send the objection.
pub(crate) async fn excess_at_capture(
    ctx: &mut Ctx,
    beleg: Uuid,
    owed: Betrag,
    kleinunternehmer: bool,
    choice: Option<Choice>,
) -> Result<Option<Betrag>, Error> {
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
    let shown = shown_tax(&f);
    let mehr = excess(shown, owed, kleinunternehmer, choice)?;
    if choice == Some(Choice::Object) && shown > owed {
        ctx.warn(
            "self_billing_objected",
            "Send your objection to the customer: from its period the credit note no longer counts as an invoice; ask for a corrected credit note or issue an invoice of your own.",
            "Schick deinen Widerspruch an den Kunden: Ab seinem Zeitraum gilt die Gutschrift nicht mehr als Rechnung; bitte um eine berichtigte Gutschrift oder stelle selbst eine Rechnung aus.",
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
    }
}
