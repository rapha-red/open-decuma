//! A received credit note ("Gutschrift"): the correction of an invoice the Mandant received, or a
//! self-billing invoice of a customer over a supply of the Mandant (§ 14 Abs. 2 Satz 5 UStG). kb
//! buchfuehrung/skonto-anzahlung-forderungsausfall.md, "Erhaltene Gutschrift: Rechnungskorrektur
//! oder Gutschrift nach § 14 Abs. 2 Satz 5 UStG", rules 1 to 6; catalog re-eingang-030 to -032,
//! ustva-kor-gutschrift-*. Pure: the reading and the capture call it.

use decuma_core::Betrag;
use serde::{Deserialize, Serialize};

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
    }
}
