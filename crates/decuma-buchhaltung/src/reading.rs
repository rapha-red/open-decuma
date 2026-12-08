//! What a reading tells beside its fields: the outcome of the reading port (a question, no
//! Beleg, a page to capture again, flags), and the checks without a provider that every reading
//! passes (`reading_checks`). A field a check names is set to `bitte_pruefen` whatever the
//! provider said; a check that decides whether or where an amount is declared holds the case for
//! the person (ADR 0039): no Regel acts on it and nothing is booked without the person.

use chrono::{Datelike, NaiveDate};
use decuma_commands::{Command, Ctx, Error, Sprache};
use decuma_core::{Betrag, Uuid};
pub use decuma_ports::{FlagCode, NotABelegKind, QuestionKind, ReadingFlag, ReadingOutcome, ReadingQuestion};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::eingang::{Belegart, Feld, Felder, Zustand};
use crate::supply_date::{IssuerAnswer, IssuerFacts, Remembered, category_by_booking, remembered};

/// The Rückfrage a reading question opens.
pub const QUESTION: &str = "reading_question";
/// The Rückfrage when the reading found no business document.
pub const NOT_A_BELEG: &str = "not_a_beleg";

/// What a check found; `fields` are the Belegdaten paths it names (`brutto`, `zeilen.0.steuer`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Finding {
    pub code: FindingCode,
    pub fields: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FindingCode {
    /// Net plus tax is not gross on a line, or the lines do not add up to the Beleg's gross.
    SumMismatch,
    /// The tax of a line is not its net times its rate, rounded to the cent.
    TaxMismatch,
    /// No Steuerschlüssel of the rule data has the rate on the day of the supply.
    RateUnknown,
    /// The issuer's USt-IdNr. has not the format of its country (format only).
    UstIdnrFormat,
    /// A Belegdatum after today or very old, or a supply far from the Belegdatum.
    DateOutOfRange,
    /// The issuer is none of the Mandant's Geschäftspartner (informational).
    IssuerUnknown,
    /// The Mandant issued the Beleg itself: an outgoing invoice, never proposed as an expense.
    IssuerIsMandant,
    /// The kind of the Beleg was set from its total and the limit of a Kleinbetragsrechnung.
    KindByTotal,
    /// A Mahnung: no invoice, nothing is proposed to book.
    DunningNotice,
    /// A credit note (correction or self-billing, gutschrift::classify): held for the person.
    CreditNote,
    /// A restaurant bill with a dish at the standard rate where food takes the reduced one: only
    /// the tax legally owed is Vorsteuer (§ 12 Abs. 2 Nr. 15, § 14c Abs. 1 UStG); no proposal.
    BewirtungFoodStandardRate,
    /// A restaurant bill without itemised positions, or with a position named only by a code: the
    /// proof of the Bewirtung is incomplete (BMF-Schreiben vom 19.11.2025, Rn. 6); a hint only.
    BewirtungItemsUnclear,
    /// More was charged than the bill asks and nothing names the difference: a tip?
    TipUnlabelled,
    /// A tip is printed on the bill and only the total with it exceeds the limit of a
    /// Kleinbetragsrechnung, but the bill names no recipient.
    TipRecipientMissing,
    /// A service charge wholly at the higher rate beside food at the lower one.
    ServiceChargeRate,
    /// The tip is named on the card slip only; a hint.
    TipOnCardSlip,
}

impl FindingCode {
    /// Decides whether or where an amount is declared: the case waits for the person
    /// (ADR 0039); no `case.ready`, so no Regel books it.
    pub fn gates(self) -> bool {
        !matches!(
            self,
            FindingCode::UstIdnrFormat
                | FindingCode::IssuerUnknown
                | FindingCode::KindByTotal
                | FindingCode::BewirtungItemsUnclear
                | FindingCode::TipOnCardSlip
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            FindingCode::SumMismatch => "sum_mismatch",
            FindingCode::TaxMismatch => "tax_mismatch",
            FindingCode::RateUnknown => "rate_unknown",
            FindingCode::UstIdnrFormat => "ust_idnr_format",
            FindingCode::DateOutOfRange => "date_out_of_range",
            FindingCode::IssuerUnknown => "issuer_unknown",
            FindingCode::IssuerIsMandant => "issuer_is_mandant",
            FindingCode::KindByTotal => "kind_by_total",
            FindingCode::DunningNotice => "dunning_notice",
            FindingCode::CreditNote => "credit_note",
            FindingCode::BewirtungFoodStandardRate => "bewirtung_food_standard_rate",
            FindingCode::BewirtungItemsUnclear => "bewirtung_items_unclear",
            FindingCode::TipUnlabelled => "tip_unlabelled",
            FindingCode::TipRecipientMissing => "tip_recipient_missing",
            FindingCode::ServiceChargeRate => "service_charge_rate",
            FindingCode::TipOnCardSlip => "tip_on_card_slip",
        }
    }

    pub fn text(self) -> (&'static str, &'static str) {
        match self {
            FindingCode::SumMismatch => (
                "Net, tax and gross of this Beleg do not add up; check the amounts.",
                "Netto, Steuer und Brutto dieses Belegs gehen nicht auf; prüfe die Beträge.",
            ),
            FindingCode::TaxMismatch => (
                "The tax does not match net amount and rate; check tax and rate.",
                "Die Steuer passt nicht zu Nettobetrag und Steuersatz; prüfe Steuer und Steuersatz.",
            ),
            FindingCode::RateUnknown => (
                "There is no such tax rate on the day of the supply; check the rate.",
                "Diesen Steuersatz gibt es am Tag der Leistung nicht; prüfe den Steuersatz.",
            ),
            FindingCode::UstIdnrFormat => (
                "The issuer's USt-IdNr. does not have the format of its country; check it.",
                "Die USt-IdNr. des Ausstellers hat nicht das Format ihres Landes; prüfe sie.",
            ),
            FindingCode::DateOutOfRange => (
                "The Belegdatum lies in the future or far back, or the Leistungsdatum far from it; check both dates.",
                "Das Belegdatum liegt in der Zukunft oder weit zurück, oder das Leistungsdatum weit davon entfernt; prüfe beide Daten.",
            ),
            FindingCode::IssuerUnknown => (
                "The issuer is none of your Geschäftspartner yet.",
                "Der Aussteller ist noch keiner deiner Geschäftspartner.",
            ),
            FindingCode::IssuerIsMandant => (
                "You issued this Beleg yourself: an outgoing invoice is no expense. Record it as income, or check the issuer.",
                "Diesen Beleg hast du selbst ausgestellt: Eine Ausgangsrechnung ist keine Ausgabe. Erfasse sie als Einnahme oder prüfe den Aussteller.",
            ),
            FindingCode::KindByTotal => (
                "The kind of the Beleg follows from its total and the limit of a Kleinbetragsrechnung.",
                "Die Belegart folgt aus dem Gesamtbetrag und der Grenze der Kleinbetragsrechnung.",
            ),
            FindingCode::DunningNotice => (
                "A Mahnung is no invoice; Decuma proposes no Buchung for it. Book the invoice it reminds of.",
                "Eine Mahnung ist keine Rechnung; Decuma schlägt dafür keine Buchung vor. Buche die Rechnung, an die sie erinnert.",
            ),
            FindingCode::CreditNote => (
                "A credit note corrects an invoice you received or bills a supply of yours; Decuma books it only with you.",
                "Eine Gutschrift korrigiert eine Rechnung, die du erhalten hast, oder rechnet über eine Leistung von dir ab; Decuma bucht sie nur mit dir.",
            ),
            FindingCode::BewirtungFoodStandardRate => (
                "This restaurant bill shows a dish at 19 percent; for food served on site 7 percent applies from 1 January 2026, and only the tax legally owed is Vorsteuer. Ask the issuer for a corrected invoice; Decuma proposes no Buchung for it.",
                "Diese Restaurantrechnung weist eine Speise mit 19 Prozent aus; für Speisen an Ort und Stelle gilt ab dem 01.01.2026 7 Prozent, und Vorsteuer ist nur die gesetzlich geschuldete Steuer. Fordere beim Aussteller eine berichtigte Rechnung an; Decuma schlägt dafür keine Buchung vor.",
            ),
            FindingCode::TipUnlabelled => (
                "More was paid than the bill asks. Proposal: a tip for the staff (an expense without Vorsteuer, on a line of its own); confirm it, or say what the difference is.",
                "Es wurde mehr bezahlt, als die Rechnung verlangt. Vorschlag: Trinkgeld für das Personal (Aufwand ohne Vorsteuer, als eigene Zeile); bestätige es oder sag, wofür der Mehrbetrag ist.",
            ),
            FindingCode::TipRecipientMissing => (
                "With the printed tip the bill exceeds the limit of a Kleinbetragsrechnung and names no recipient. Until it is clear who the recipient is, there is no Vorsteuer. Say in the question of this case whether your name is on the bill; if not, ask the restaurant for a corrected one.",
                "Mit dem gedruckten Trinkgeld liegt die Rechnung über der Grenze der Kleinbetragsrechnung und nennt keinen Rechnungsempfänger. Bis der Empfänger geklärt ist, gibt es keine Vorsteuer. Gib in der Rückfrage dieses Vorgangs an, ob euer Name auf der Rechnung steht. Wenn nicht, lass dir eine berichtigte Rechnung geben.",
            ),
            FindingCode::ServiceChargeRate => (
                "The service charge shows only the higher rate although the bill has food at the lower one; it shares the rates of food and drinks. Check the rate, or ask the restaurant for a corrected bill.",
                "Der Bedienungszuschlag steht ganz unter dem höheren Steuersatz, obwohl die Rechnung Speisen zum niedrigeren Satz enthält; er teilt die Sätze der Speisen und Getränke. Prüfe den Steuersatz oder lass dir eine berichtigte Rechnung geben.",
            ),
            FindingCode::TipOnCardSlip => (
                "The tip stands on the card slip only; have the staff receipt it on the bill next time.",
                "Das Trinkgeld steht nur auf dem Kartenbeleg; lass es dir beim nächsten Mal vom Personal auf der Rechnung quittieren.",
            ),
            FindingCode::BewirtungItemsUnclear => (
                "For the deduction of a Bewirtung the bill names each dish and drink; a total or a mere code is not enough. Ask the restaurant for an itemised bill.",
                "Für den Abzug einer Bewirtung bezeichnet die Rechnung jede Speise und jedes Getränk einzeln; eine Summe oder eine bloße Nummer reicht nicht. Fordere beim Restaurant eine Rechnung mit Einzelpositionen an.",
            ),
        }
    }
}

/// What the checks compare against: rule data and Mandant data of the day.
#[derive(Clone, Debug)]
pub struct CheckContext {
    pub today: NaiveDate,
    /// The rates the Steuerschlüssel of the rule data know on the day of the supply.
    pub rates: Vec<Betrag>,
    /// The USt-IdNr. formats per country (rule data `ustid/format`).
    pub ust_formats: Vec<(String, Vec<String>)>,
    /// Names of the Mandant's Geschäftspartner.
    pub known_issuers: Vec<String>,
    /// The Mandant's own names (display name, Betriebe).
    pub mandant_names: Vec<String>,
    pub mandant_ust_idnr: Option<String>,
    /// A Belegdatum older than this many days is out of range.
    pub max_age_days: i64,
    /// A Leistungsdatum more than this many days from the Belegdatum is out of range.
    pub max_supply_gap_days: i64,
    /// The standard rate a restaurant bill may not show on food on the day of the supply (the
    /// question `rueckfrage_einziger_satz` of the Kategorie bewirtung); none before 2026.
    pub bewirtung_food_rate: Option<Betrag>,
    /// The limit of a Kleinbetragsrechnung that day (§ 33 Satz 1 UStDV).
    pub small_invoice_limit: Option<Betrag>,
}

/// A printed tip inside the total of the bill: the total is taken without it, so that the lines add
/// up and the limit of a Kleinbetragsrechnung is compared without it (kb umsatzsteuer/bewirtung-und-
/// gemischt-genutzte-kosten.md, "Trinkgeld"; Abschnitt 10.1 Abs. 5 Satz 3 UStAE).
pub fn tip_outside_total(f: &mut Felder) {
    let Some(tip) = f.tip.as_ref().map(|t| t.wert) else {
        return;
    };
    let lines: Betrag = f.zeilen.iter().filter_map(|z| z.brutto.as_ref()).map(|b| b.wert).sum();
    if let Some(b) = f.brutto.as_mut()
        && !lines.is_zero()
        && b.wert == lines + tip
    {
        b.wert = lines;
    }
}

// ponytail: a word list of dishes, no judgement on the bill (kb bewirtung-und-gemischt-genutzte-
// kosten.md: a position not recognisable as food is booked as shown); extend when misses show up.
const SPEISEN: [&str; 44] = [
    "schnitzel",
    "steak",
    "suppe",
    "salat",
    "pizza",
    "pasta",
    "nudel",
    "spaghetti",
    "burger",
    "pommes",
    "braten",
    "fisch",
    "lachs",
    "huhn",
    "hähnchen",
    "haehnchen",
    "menü",
    "menue",
    "gericht",
    "brot",
    "dessert",
    "kuchen",
    "torte",
    "wurst",
    "käse",
    "gulasch",
    "risotto",
    "lasagne",
    "curry",
    "sandwich",
    "frühstück",
    "vorspeise",
    "hauptspeise",
    "nachspeise",
    "beilage",
    "kartoffel",
    "gemüse",
    "filet",
    "knödel",
    "spätzle",
    "maultasche",
    "flammkuchen",
    "omelett",
    "tapas",
];
/// Words that name no dish or drink: a position named only by them and numbers is a code.
const CODE_WOERTER: [&str; 9] = [
    "artikel", "art", "pos", "position", "nr", "item", "plu", "produkt", "ware",
];

/// Whether a position text names a dish (a word of `SPEISEN` in it, case-insensitive).
pub fn is_food(text: &str) -> bool {
    let t = text.to_lowercase();
    SPEISEN.iter().any(|w| t.contains(w))
}

/// Whether a position is named only by letters, numbers or symbols ("Artikel 12").
pub fn code_only(text: &str) -> bool {
    text.to_lowercase()
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .all(|w| CODE_WOERTER.contains(&w) || w.chars().count() < 2)
}

// ponytail: plausibility spans, no rule of law; configurable per installation if one asks.
pub const MAX_AGE_DAYS: i64 = 3653;
pub const MAX_SUPPLY_GAP_DAYS: i64 = 366;

fn same_name(a: &str, b: &str) -> bool {
    let n = |s: &str| {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let a = n(a);
    !a.is_empty() && a == n(b)
}

/// The checks without a provider; pure, for the open layer and for an embedding product.
pub fn reading_checks(f: &Felder, c: &CheckContext) -> Vec<Finding> {
    let mut out = vec![];
    let mut add = |code, fields: Vec<String>| out.push(Finding { code, fields });
    let cent = Betrag::new(1, 2);
    let mut summe = Some(Betrag::ZERO);
    for (i, z) in f.zeilen.iter().enumerate() {
        let p = |n: &str| format!("zeilen.{i}.{n}");
        let (netto, satz, steuer, brutto) = (
            z.netto.as_ref().map(|x| x.wert),
            z.steuersatz.as_ref().map(|x| x.wert),
            z.steuer.as_ref().map(|x| x.wert),
            z.brutto.as_ref().map(|x| x.wert),
        );
        if let (Some(n), Some(s), Some(b)) = (netto, steuer, brutto)
            && n + s != b
        {
            add(FindingCode::SumMismatch, vec![p("netto"), p("steuer"), p("brutto")]);
        }
        // The issuer rounds the tax to the cent, half up (Abschnitt 14.5 Abs. 20 Satz 3 UStAE); a
        // till computes it from the gross price (§ 35 Abs. 1 UStDV): either is no mismatch.
        // ponytail: a tax summed over rounded items may differ by a cent more; tolerate if seen.
        if let (Some(r), Some(s)) = (satz, steuer) {
            let aus_netto = netto.map(|n| crate::regeln::steuer_aus_netto(n, r));
            let aus_brutto = brutto.map(|b| crate::regeln::steuer_aus_brutto(b, r));
            if (aus_netto.is_some() || aus_brutto.is_some())
                && ![aus_netto, aus_brutto].iter().flatten().any(|x| (*x - s).abs() < cent)
            {
                add(FindingCode::TaxMismatch, vec![p("steuer"), p("steuersatz")]);
            }
        }
        if let Some(r) = satz
            && !r.is_zero()
            && !c.rates.iter().any(|x| x.normalize() == r.normalize())
        {
            add(FindingCode::RateUnknown, vec![p("steuersatz")]);
        }
        summe = match (summe, brutto.or_else(|| Some(netto? + steuer?))) {
            (Some(a), Some(b)) => Some(a + b),
            _ => None,
        };
    }
    if let (Some(s), Some(b)) = (summe, &f.brutto)
        && !f.zeilen.is_empty()
        && s != b.wert
    {
        add(FindingCode::SumMismatch, vec!["brutto".into()]);
    }
    if let Some(u) = &f.issuer_ust_idnr
        && !crate::partner::format_gueltig(&u.wert, &c.ust_formats)
    {
        add(FindingCode::UstIdnrFormat, vec!["issuer_ust_idnr".into()]);
    }
    let mut datum = vec![];
    let beleg = f.belegdatum.as_ref().map(|x| x.wert);
    let leistung = f.leistungsdatum.as_ref().map(|x| x.wert);
    if let Some(b) = beleg
        && (b > c.today || (c.today - b).num_days() > c.max_age_days)
    {
        datum.push("belegdatum".to_string());
    }
    // A supply after today is plausible (a ticket bought ahead; kb belegfunktion-und-aufbewahrung.md,
    // "Tag der Leistung, wenn der Beleg keinen nennt", Regel 6): only its distance to the Belegdatum counts.
    if let Some(l) = leistung
        && beleg.is_some_and(|b| (l - b).num_days().abs() > c.max_supply_gap_days)
    {
        datum.push("leistungsdatum".to_string());
    }
    if !datum.is_empty() {
        add(FindingCode::DateOutOfRange, datum);
    }
    let total = f.brutto_gesamt();
    let tip = f.tip.as_ref().map(|t| t.wert).filter(|t| *t > Betrag::ZERO);
    let evidence = f.tip_evidence.as_ref().map(|e| e.wert);
    if let (Some(t), Some(paid)) = (total, f.amount_charged.as_ref().map(|a| a.wert))
        && paid > t + tip.unwrap_or_default()
    {
        add(FindingCode::TipUnlabelled, vec!["amount_charged".into()]);
    }
    if let (Some(t), Some(tip), Some(limit)) = (total, tip, c.small_invoice_limit)
        && evidence == Some(crate::eingang::TipEvidence::Printed)
        && t <= limit
        && t + tip > limit
        && f.empfaenger.is_none()
    {
        add(FindingCode::TipRecipientMissing, vec!["empfaenger".into()]);
    }
    if tip.is_some() && evidence == Some(crate::eingang::TipEvidence::CardSlip) {
        add(FindingCode::TipOnCardSlip, vec!["tip".into()]);
    }
    let rate = |z: &crate::eingang::ZeileFelder| z.steuersatz.as_ref().map(|s| s.wert);
    if let Some(low) = f.zeilen.iter().filter_map(rate).min()
        && !f.service_charge.is_empty()
        && f.service_charge.iter().filter_map(rate).all(|r| r > low)
    {
        add(FindingCode::ServiceChargeRate, vec!["service_charge".into()]);
    }
    let eigener_name = f
        .aussteller
        .as_ref()
        .is_some_and(|a| c.mandant_names.iter().any(|n| same_name(&a.wert, n)));
    let eigene_nummer = f.issuer_ust_idnr.as_ref().is_some_and(|u| {
        c.mandant_ust_idnr
            .as_deref()
            .is_some_and(|m| crate::partner::normalisieren(m) == crate::partner::normalisieren(&u.wert))
    });
    if eigener_name || eigene_nummer {
        // Another issuer's name beside the own number: the number is the doubtful field.
        let field = if eigener_name || f.aussteller.is_none() {
            "aussteller"
        } else {
            "issuer_ust_idnr"
        };
        add(FindingCode::IssuerIsMandant, vec![field.into()]);
    } else if let Some(a) = &f.aussteller
        && !c.known_issuers.iter().any(|n| same_name(&a.wert, n))
    {
        add(FindingCode::IssuerUnknown, vec![]);
    }
    // A restaurant bill from 2026: each itemised position (kb umsatzsteuer/bewirtung-und-gemischt-
    // genutzte-kosten.md, "Ergebnis", Beleg mit beiden Sätzen; BMF-Schreiben vom 19.11.2025, Rn. 6;
    // catalog re-lesen-004).
    let bewirtung = matches!(f.belegart.as_ref().map(|x| x.wert), Some(Belegart::BewirtungBeleg))
        || f.zeilen
            .iter()
            .any(|z| z.kategorie.as_ref().is_some_and(|k| k.wert == "bewirtung"));
    if let (true, Some(satz)) = (bewirtung, c.bewirtung_food_rate) {
        let speise: Vec<String> = f
            .positions
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.steuersatz
                    .as_ref()
                    .is_some_and(|s| s.wert.normalize() == satz.normalize())
                    && p.drink.map_or_else(|| is_food(&p.text.wert), |d| !d)
            })
            .map(|(i, _)| format!("positions.{i}.steuersatz"))
            .collect();
        if !speise.is_empty() {
            add(FindingCode::BewirtungFoodStandardRate, speise);
        }
        let code: Vec<String> = f
            .positions
            .iter()
            .enumerate()
            .filter(|(_, p)| code_only(&p.text.wert))
            .map(|(i, _)| format!("positions.{i}.text"))
            .collect();
        if f.positions.is_empty() || !code.is_empty() {
            add(FindingCode::BewirtungItemsUnclear, code);
        }
    }
    match f.belegart.as_ref().map(|x| x.wert) {
        Some(Belegart::DunningNotice) => add(FindingCode::DunningNotice, vec![]),
        Some(Belegart::CreditNote) => add(FindingCode::CreditNote, vec![]),
        _ => {}
    }
    out
}

/// The gross total of a Beleg in euro: a foreign currency at the rate that holds for its Vorsteuer
/// (the month of the supply, § 16 Abs. 6 Satz 1 UStG); none without a published rate.
pub(crate) async fn total_in_euro(ctx: &mut Ctx, f: &Felder) -> Result<Option<Betrag>, Error> {
    let Some(total) = f.brutto_gesamt() else {
        return Ok(None);
    };
    let Some(w) = f
        .waehrung
        .as_ref()
        .map(|w| w.wert.trim().to_uppercase())
        .filter(|w| w != "EUR")
    else {
        return Ok(Some(total));
    };
    let Some(supply) = f.leistungsdatum.as_ref().map(|d| d.wert) else {
        return Ok(None);
    };
    Ok(crate::waehrung::finden(ctx, &w, crate::ausgaben::monat(supply))
        .await?
        .map(|k| crate::ausgaben::umrechnen(total, k.kurs)))
}

/// Sets the kind of a read invoice from its total (§ 33 Satz 1 UStDV, "nicht übersteigt"): up to
/// `limit` a `rechnung` is a `kleinbetragsrechnung`, above it a `kleinbetragsrechnung` is a
/// `rechnung`; the other kinds stay. A Kleinbetragsrechnung needs a rate on every line
/// (§ 33 Satz 1 Nr. 4 UStDV; not for § 13b, § 33 Satz 3 UStDV: a line without tax stays a
/// `rechnung`). `total` is in euro, none when no rate converts it; `undecided`: whether § 13b UStG
/// applies is open (issuer abroad or of unknown seat). Either way it is no Kleinbetragsrechnung
/// (kb umsatzsteuer/rechnungsanforderungen-vorsteuer.md, "Kleinbetragsrechnung und Fahrausweis":
/// first the kind of supply, then the amount; catalog re-eingang-036). True when it changed the kind.
pub fn kind_by_total(f: &mut Felder, limit: Betrag, total: Option<Betrag>, undecided: bool) -> bool {
    if f.brutto_gesamt().is_none() {
        return false;
    }
    let small = total.is_some_and(|t| t <= limit) && !undecided;
    let mit_satz = !f.zeilen.is_empty()
        && f.zeilen
            .iter()
            .all(|z| z.steuersatz.as_ref().is_some_and(|s| s.wert > Betrag::ZERO));
    let Some(art) = f.belegart.as_mut() else {
        return false;
    };
    let neu = match art.wert {
        Belegart::Rechnung if small && mit_satz => Belegart::Kleinbetragsrechnung,
        Belegart::Kleinbetragsrechnung if !small => Belegart::Rechnung,
        _ => return false,
    };
    art.wert = neu;
    true
}

/// Splits `zeilen[0].netto` or `zeilen.0.netto` into its steps.
fn steps(path: &str) -> Vec<String> {
    path.replace('[', ".")
        .replace(']', "")
        .split('.')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn at<'a>(v: &'a mut Value, path: &str) -> Option<&'a mut Value> {
    let mut v = v;
    for s in steps(path) {
        v = match s.parse::<usize>() {
            Ok(i) => v.get_mut(i)?,
            Err(_) => v.get_mut(&s)?,
        };
    }
    Some(v)
}

/// Sets every field the findings name to `bitte_pruefen`.
pub fn mark(f: &mut Felder, findings: &[Finding]) {
    let Ok(mut v) = serde_json::to_value(&*f) else {
        return;
    };
    for p in findings.iter().flat_map(|x| &x.fields) {
        if let Some(feld) = at(&mut v, p).filter(|x| x.get("zustand").is_some()) {
            feld["zustand"] = json!(Zustand::BittePruefen);
        }
    }
    if let Ok(neu) = serde_json::from_value(v) {
        *f = neu;
    }
}

/// The Belegdaten with `field` set to `value` as the person answered it; refused when the value
/// does not fit the field.
pub fn set_field(f: &Felder, field: &str, value: &str) -> Result<Felder, Error> {
    let mut v = serde_json::to_value(f).map_err(crate::internal)?;
    let st = steps(field);
    let mut ziel = &mut v;
    for (n, s) in st.iter().enumerate() {
        let next = st.get(n + 1).map(|x| x.parse::<usize>().is_ok());
        ziel = match s.parse::<usize>() {
            Ok(i) => {
                let a = ziel.as_array_mut().ok_or_else(|| unfit(field))?;
                while a.len() <= i {
                    a.push(json!({}));
                }
                &mut a[i]
            }
            Err(_) => {
                let o = ziel.as_object_mut().ok_or_else(|| unfit(field))?;
                o.entry(s.clone())
                    .or_insert(if next == Some(true) { json!([]) } else { json!({}) })
            }
        };
    }
    *ziel = json!({ "wert": value, "zustand": "gelesen" });
    serde_json::from_value(v).map_err(|_| unfit(field))
}

fn unfit(field: &str) -> Error {
    crate::validation(
        format!("the answer does not fit the field {field}"),
        format!("Die Antwort passt nicht zum Feld {field}."),
    )
    .next("Answer with one of the options, or with a value of the field's kind (a date as YYYY-MM-DD, an amount as 12.34).")
    .next_de("Antworte mit einer der Möglichkeiten oder mit einem passenden Wert (ein Datum, ein Betrag).")
}

/// A flag that decides whether or where an amount is declared holds the case like a gating finding
/// (ADR 0039): no `case.ready`, so no Regel and no decision port acts on it. A tax shown without
/// basis decides whether a Vorsteuer is declared (§ 14c Abs. 1, § 15 Abs. 1 Satz 1 Nr. 1 UStG); a
/// Beleg that is no invoice, or describes the service too vaguely, whether a Vorsteuer is
/// deductible (§ 15 Abs. 1 Satz 1 Nr. 1 Satz 2, § 14 Abs. 4 UStG); a picture differing from the
/// data, which amounts; a useful life, the year of the expense. Paid and handwritten only point out.
pub fn flag_gates(c: FlagCode) -> bool {
    !matches!(c, FlagCode::AlreadyPaid | FlagCode::HandwrittenAddition)
}

/// An invoice defect: it holds the Vorsteuer, not the expense.
pub fn flag_is_defect(c: FlagCode) -> bool {
    matches!(c, FlagCode::InvoiceToRequest | FlagCode::DescriptionTooVague)
}

/// The flags of a reading outcome (beside the fields or beside its question), as the gates read
/// them. A handwritten addition on an amount (its field names brutto, netto, steuer or a rate)
/// decides which amount is booked like a picture that differs from the data: the kb says nothing
/// on it, so it holds the case (ADR 0039) and counts as `ImagePartDiffers`; elsewhere it only
/// points out. The Hinweise are written from the outcome itself, not from this list.
pub fn flags_of(o: &ReadingOutcome) -> Vec<FlagCode> {
    let flags = match o {
        ReadingOutcome::Flagged { flags } => flags,
        ReadingOutcome::Question(q) => &q.flags,
        _ => return vec![],
    };
    flags
        .iter()
        .map(|f| match (f.code, f.field.as_deref()) {
            (FlagCode::HandwrittenAddition, Some(x)) if ["brutto", "netto", "steuer"].iter().any(|a| x.contains(a)) => {
                FlagCode::ImagePartDiffers
            }
            (c, _) => c,
        })
        .collect()
}

/// Whether the reading flagged a handwritten change of an amount (its field names brutto, netto,
/// steuer or a rate).
pub fn handwritten_amount(o: &ReadingOutcome) -> bool {
    let flags = match o {
        ReadingOutcome::Flagged { flags } => flags,
        ReadingOutcome::Question(q) => &q.flags,
        _ => return false,
    };
    flags.iter().any(|f| {
        f.code == FlagCode::HandwrittenAddition
            && f.field
                .as_deref()
                .is_some_and(|x| ["brutto", "netto", "steuer"].iter().any(|a| x.contains(a)))
    })
}

/// The outcome of the last reading of a Beleg, as committed (Event `beleg.reading_outcome`).
async fn stored_outcome(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<ReadingOutcome>, Error> {
    let o: Option<Value> = sqlx::query_scalar(
        "select payload->'outcome' from event where type = 'beleg.reading_outcome' and payload->>'beleg_id' = $1::text
         order by seq desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?;
    Ok(o.and_then(|o| serde_json::from_value::<ReadingOutcome>(o).ok()))
}

/// The flags of the last reading of a Beleg, as committed (Event `beleg.reading_outcome`).
pub(crate) async fn stored_flags(ctx: &mut Ctx, beleg: Uuid) -> Result<Vec<FlagCode>, Error> {
    Ok(stored_outcome(ctx, beleg)
        .await?
        .map(|o| flags_of(&o))
        .unwrap_or_default())
}

/// The answers to "who changed the amount and why" (kb buchfuehrung/hinweise-beim-lesen-eines-
/// belegs.md, "Handschriftliche Änderung eines Betrags"; Abschnitt 14.11 Abs. 2, 10.1 Abs. 5 Satz 3
/// UStAE, § 17 Abs. 1 UStG, § 31 Abs. 5 UStDV), with the next step each one gives.
pub const HANDWRITTEN_ANSWERS: [(&str, &str, &str, &str, &str); 4] = [
    (
        "issuer_at_issue",
        "The issuer changed it when he issued the invoice",
        "Der Aussteller hat ihn beim Ausstellen geändert",
        "The changed amount is the invoice: confirm or correct the Belegdaten to it, then book.",
        "Der geänderte Betrag ist die Rechnung: Bestätige oder korrigiere die Belegdaten darauf, dann buche.",
    ),
    (
        "tip_for_staff",
        "A tip for the staff was added",
        "Ein Trinkgeld für das Personal wurde ergänzt",
        "The Vorsteuer comes only from the printed amount; the tip is an expense without Vorsteuer: book it as a line of its own with VST_KEINE.",
        "Die Vorsteuer kommt nur aus dem gedruckten Betrag; das Trinkgeld ist Aufwand ohne Vorsteuer: Buche es als eigene Zeile ohne Vorsteuer.",
    ),
    (
        "agreed_reduction",
        "A price reduction was agreed later",
        "Eine Minderung wurde nachträglich vereinbart",
        "The invoice stays as printed: book it with the printed amounts; the reduction lowers the Vorsteuer in the period it was agreed (§ 17 Abs. 1 UStG).",
        "Die Rechnung bleibt wie gedruckt: Buche sie mit den gedruckten Beträgen; die Minderung kürzt die Vorsteuer im Zeitraum der Vereinbarung (§ 17 Abs. 1 UStG).",
    ),
    (
        "recipient_or_unknown",
        "I changed it, or I do not know who did",
        "Ich habe ihn geändert, oder ich weiß nicht, wer",
        "The printed amount counts: book the invoice with the printed amounts and ask the issuer for a corrected invoice (§ 31 Abs. 5 UStDV).",
        "Es gilt der gedruckte Betrag: Buche die Rechnung mit den gedruckten Beträgen und fordere beim Aussteller eine berichtigte Rechnung an (§ 31 Abs. 5 UStDV).",
    ),
];
/// The marker of a question whose answer is only recorded, in its `bezug`.
pub(crate) const RECORD_ONLY: &str = "record_only";

/// Opens a question with choices that only a person answers; the answer is recorded, nothing is booked by it.
/// A question on a payment names its bank line (`bank_line`): its amount is the case's amount
/// (`batch::case_item`) while the case has no Beleg.
pub async fn ask(
    ctx: &mut Ctx,
    vorgang: Uuid,
    (en, de): (&str, &str),
    answers: &[(&str, &str, &str)],
    bank_line: Option<Uuid>,
) -> Result<(), Error> {
    let c: Vec<Choice> = answers
        .iter()
        .map(|(code, en, de)| choice(code, en, de, vec![]))
        .collect();
    let codes: Vec<&str> = c.iter().map(|x| x.code.as_str()).collect();
    let mut bezug = choices_bezug(&c, None, None);
    bezug["frage_en"] = json!(en);
    bezug["frage_de"] = json!(de);
    bezug[RECORD_ONLY] = json!(true);
    if let Some(u) = bank_line {
        bezug["bankumsatz_id"] = json!(u);
    }
    crate::eingang::rueckfrage_anlegen(ctx, vorgang, QUESTION, &codes, bezug).await?;
    Ok(())
}

/// The marker of the question on a handwritten amount in its `bezug`.
pub const HANDWRITTEN: &str = "handwritten_amount";

/// Opens the question who changed an amount by hand and why, once per Vorgang, for a reading that
/// flagged it (`handwritten_amount`): checking the Belegdaten alone does not settle which amount counts.
pub(crate) async fn open_handwritten_question(ctx: &mut Ctx, vorgang: Uuid, beleg: Uuid) -> Result<(), Error> {
    let da: bool = sqlx::query_scalar(
        "select exists(select 1 from rueckfrage where vorgang_id = $1 and art = $2 and bezug->>$3 = 'true')",
    )
    .bind(vorgang)
    .bind(QUESTION)
    .bind(HANDWRITTEN)
    .fetch_one(ctx.db())
    .await?;
    if da {
        return Ok(());
    }
    let c: Vec<Choice> = HANDWRITTEN_ANSWERS
        .iter()
        .map(|(code, en, de, _, _)| choice(code, en, de, vec![]))
        .collect();
    let codes: Vec<&str> = c.iter().map(|x| x.code.as_str()).collect();
    let mut bezug = choices_bezug(&c, None, None);
    bezug["frage_en"] = json!("An amount on this Beleg was changed by hand. Who changed it, and why?");
    bezug["frage_de"] = json!("Ein Betrag auf diesem Beleg wurde von Hand geändert. Wer hat ihn geändert, und warum?");
    bezug["beleg_id"] = json!(beleg);
    bezug[HANDWRITTEN] = json!(true);
    crate::eingang::rueckfrage_anlegen(ctx, vorgang, QUESTION, &codes, bezug).await?;
    Ok(())
}

/// The marker of the question on the recipient of a bill whose printed tip lifts it over the limit, in its `bezug`.
pub const TIP_RECIPIENT: &str = "tip_recipient";
pub const NAME_ON_INVOICE: &str = "name_on_invoice";
pub const NAME_NOT_ON_INVOICE: &str = "name_not_on_invoice";
pub const CORRECTED_DOCUMENT: &str = "corrected_document";
/// The inputs of `corrected_document`.
const CORRECTED_BELEG: &str = "corrected_beleg_id";
const CORRECTED_RECEIVED: &str = "amendment_received_on";

/// Opens the question whether the own name stands on such a bill, once per Beleg (kb umsatzsteuer/bewirtung-und-
/// gemischt-genutzte-kosten.md, "Ergebnis"; catalog re-lesen-023): a typed name changes nothing on the invoice
/// (Abschnitt 14.11 Abs. 2 Satz 3 UStAE).
pub(crate) async fn open_tip_recipient_question(ctx: &mut Ctx, vorgang: Uuid, beleg: Uuid) -> Result<(), Error> {
    if tip_recipient(ctx, beleg).await?.is_some() {
        return Ok(());
    }
    let input = |field: &str, input| ChoiceInput {
        field: field.into(),
        input,
        proposal: None,
        options: vec![],
    };
    let c = vec![
        choice(
            NAME_ON_INVOICE,
            "Our name is on the invoice (overlooked when reading)",
            "Unser Name steht auf der Rechnung (beim Lesen übersehen)",
            vec![],
        ),
        choice(
            CORRECTED_DOCUMENT,
            "The restaurant corrected the invoice (the corrected Beleg is filed)",
            "Der Bewirtungsbetrieb hat die Rechnung berichtigt (der berichtigte Beleg liegt vor)",
            vec![
                input(CORRECTED_BELEG, ChoiceInputKind::Id),
                input(CORRECTED_RECEIVED, ChoiceInputKind::Date),
            ],
        ),
        choice(
            NAME_NOT_ON_INVOICE,
            "Our name is not on it",
            "Unser Name steht nicht darauf",
            vec![],
        ),
    ];
    let codes: Vec<&str> = c.iter().map(|x| x.code.as_str()).collect();
    let mut bezug = choices_bezug(&c, None, None);
    bezug["frage_en"] = json!(
        "With the printed tip this bill exceeds the limit of a Kleinbetragsrechnung and no recipient was read. Is your name on it?"
    );
    bezug["frage_de"] = json!(
        "Mit dem gedruckten Trinkgeld liegt diese Rechnung über der Grenze der Kleinbetragsrechnung, und ein Empfänger wurde nicht gelesen. Steht euer Name darauf?"
    );
    bezug["beleg_id"] = json!(beleg);
    bezug[TIP_RECIPIENT] = json!(true);
    crate::eingang::rueckfrage_anlegen(ctx, vorgang, QUESTION, &codes, bezug).await?;
    Ok(())
}

/// The question of [`open_tip_recipient_question`] on a Beleg, if asked: its answer and, with a corrected document,
/// the day that arrived.
async fn tip_recipient(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<(Option<String>, Option<NaiveDate>)>, Error> {
    let r: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "select case when zustand = 'beantwortet' then antwort end, bezug->>$4 from rueckfrage
          where art = $2 and bezug->>'beleg_id' = $1::text and bezug->>$3 = 'true' order by erstellt_am desc limit 1",
    )
    .bind(beleg)
    .bind(QUESTION)
    .bind(TIP_RECIPIENT)
    .bind(CORRECTED_RECEIVED)
    .fetch_optional(ctx.db())
    .await?;
    Ok(r.map(|(a, d)| (a, d.and_then(|d| d.parse().ok()))))
}

/// The answer to it.
pub(crate) async fn tip_recipient_answer(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<String>, Error> {
    Ok(tip_recipient(ctx, beleg).await?.and_then(|t| t.0))
}

/// The answer in the Vorschlag; true when the question holds the case no longer.
pub(crate) async fn apply_tip_recipient(
    ctx: &mut Ctx,
    beleg: Uuid,
    e: Option<&mut crate::erfassung::Erfassung>,
) -> Result<bool, Error> {
    let (answer, received) = tip_recipient(ctx, beleg).await?.unwrap_or_default();
    if let Some(e) = e {
        e.auf_berichtigung_warten |= answer.as_deref() == Some(NAME_NOT_ON_INVOICE);
        e.berichtigung_zugang = e.berichtigung_zugang.or(received);
    }
    Ok(answer.is_some())
}

fn not_in_the_future(ctx: &Ctx, received: NaiveDate) -> Result<(), Error> {
    if received <= ctx.heute() {
        return Ok(());
    }
    Err(crate::validation(
        "the correction cannot have arrived after today",
        "Die Berichtigung kann nicht nach heute eingegangen sein.",
    )
    .next("Give the day it arrived.")
    .next_de("Gib den Tag an, an dem sie da war."))
}

/// The corrected bill arrived after "not on it" (incoming_invoice.receive_amendment): true when the Beleg carries
/// that question. Only the corrected document itself settles it.
pub(crate) async fn tip_recipient_corrected(
    ctx: &mut Ctx,
    beleg: Uuid,
    corrected: Option<Uuid>,
    received: NaiveDate,
) -> Result<bool, Error> {
    // Not asked, or the name is on it: another detail was waited for.
    match tip_recipient(ctx, beleg).await? {
        None => return Ok(false),
        Some((Some(a), _)) if a == NAME_ON_INVOICE => return Ok(false),
        Some(_) => {}
    }
    not_in_the_future(ctx, received)?;
    if !by_person(ctx) {
        return Err(Error::new(
            decuma_commands::Code::NeedsHuman,
            "a person says that the corrected bill names the own company",
        )
        .de("Dass die berichtigte Rechnung auf euren Namen lautet, bestätigt ein Mensch.")
        .next("Ask a person of the Mandant to record the corrected bill.")
        .next_de("Bitte eine Person, die Berichtigung zu erfassen."));
    }
    let Some(corrected) = corrected.filter(|c| *c != beleg) else {
        return Err(hold_tip_not_on_invoice());
    };
    sqlx::query(
        "update rueckfrage set antwort = $3, bezug = bezug || $4, zustand = 'beantwortet', beantwortet_am = $5
          where art = $2 and bezug->>'beleg_id' = $1::text and bezug->>$6 = 'true'",
    )
    .bind(beleg)
    .bind(QUESTION)
    .bind(CORRECTED_DOCUMENT)
    .bind(json!({ CORRECTED_BELEG: corrected, CORRECTED_RECEIVED: received }))
    .bind(ctx.now)
    .bind(TIP_RECIPIENT)
    .execute(ctx.db())
    .await?;
    Ok(true)
}

/// The marker of the question on the day of the supply of an own invoice in its `bezug`.
pub const OWN_SUPPLY_DATE: &str = "own_supply_date";
pub const CONFIRM_SUPPLY_DATE: &str = "confirm_supply_date";

/// An own invoice without a day of the supply under Sollversteuerung (kb buchfuehrung/
/// belegfunktion-und-aufbewahrung.md, "Tag der Leistung, wenn der Beleg keinen nennt", "Eigene
/// Rechnung als Beleg", Regel 8; § 13 Abs. 1 Nr. 1 Buchst. a UStG; re-lesen-002): the day is asked
/// with the Belegdatum as proposal, valid only when confirmed; the Voranmeldung of the Belegdatum's
/// period is held until the answer (decuma_meldung, check `own_supply_date_open`). No question under
/// Istversteuerung or for a Kleinunternehmer. True when the question is open.
pub(crate) async fn open_own_supply_date_question(
    ctx: &mut Ctx,
    vorgang: Uuid,
    beleg: Uuid,
    f: &Felder,
) -> Result<bool, Error> {
    let Some(datum) = f.belegdatum.as_ref().map(|d| d.wert) else {
        return Ok(false);
    };
    let st = crate::regeln::status(ctx, datum).await?;
    if st.ist || st.kleinunternehmer || f.leistungsdatum.is_some() || f.supply_period.is_some() {
        return Ok(false);
    }
    let da: Option<String> = sqlx::query_scalar(
        "select zustand from rueckfrage where vorgang_id = $1 and art = $2 and bezug->>$3 = 'true' order by erstellt_am desc limit 1",
    )
    .bind(vorgang)
    .bind(QUESTION)
    .bind(OWN_SUPPLY_DATE)
    .fetch_optional(ctx.db())
    .await?;
    if let Some(z) = da {
        return Ok(z != "beantwortet");
    }
    let c = vec![choice(
        CONFIRM_SUPPLY_DATE,
        "Confirm the day of the supply",
        "Tag der Leistung bestätigen",
        vec![ChoiceInput {
            field: "leistungsdatum".into(),
            input: ChoiceInputKind::Date,
            proposal: Some(datum.to_string()),
            options: vec![],
        }],
    )];
    let mut bezug = choices_bezug(
        &c,
        Some((
            "The invoice names no day of the supply (§ 14 Abs. 4 Satz 1 Nr. 6 UStG); the proposal is the Belegdatum and holds only when you confirm it. Add the day to the invoice (§ 31 Abs. 5 UStDV).",
            "Die Rechnung nennt keinen Tag der Leistung (§ 14 Abs. 4 Satz 1 Nr. 6 UStG); der Vorschlag ist das Belegdatum und gilt erst, wenn du ihn bestätigst. Ergänze den Tag auf der Rechnung (§ 31 Abs. 5 UStDV).",
        )),
        None,
    );
    bezug["frage_en"] = json!("When did you perform the supply of this invoice?");
    bezug["frage_de"] = json!("Wann hast du die Leistung dieser Rechnung erbracht?");
    bezug["beleg_id"] = json!(beleg);
    bezug["belegdatum"] = json!(datum);
    bezug[OWN_SUPPLY_DATE] = json!(true);
    crate::eingang::rueckfrage_anlegen(ctx, vorgang, QUESTION, &[CONFIRM_SUPPLY_DATE], bezug).await?;
    Ok(true)
}

/// Whether the question on a handwritten amount of this Beleg is open (asked and not answered).
async fn handwritten_open(ctx: &mut Ctx, beleg: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from beleg b join rueckfrage r on r.vorgang_id = b.vorgang_id
           where b.id = $1 and r.art = $2 and r.bezug->>$3 = 'true' and r.zustand <> 'beantwortet')",
    )
    .bind(beleg)
    .bind(QUESTION)
    .bind(HANDWRITTEN)
    .fetch_one(ctx.db())
    .await?)
}

/// Whether a person confirmed or corrected the Belegdaten (beleg_data.correct) after the reading
/// `seq` (its log entry) that flagged a picture differing from the data; the other gating flags are
/// settled by their own answers (flag_hold). Only a correction a person sent counts (`by_person`):
/// an automated one is applied but checks nothing.
// ponytail: scans the command log of the Mandant by command name; only runs for a flagged Beleg.
async fn checked_after_reading(ctx: &mut Ctx, beleg: Uuid, seq: i64) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from command_log c where c.command = $2 and c.payload->>'beleg_id' = $1::text
           and c.actor->>'kind' = 'human' and c.seq > $3)",
    )
    .bind(beleg)
    .bind(<crate::erfassung::BelegdatenKorrigieren as decuma_commands::Command>::NAME)
    .bind(seq)
    .fetch_one(ctx.db())
    .await?)
}

/// The holds only a person releases (kb hinweise-beim-lesen-eines-belegs.md, "Wer die Wahl trifft",
/// Prüfung der gelesenen Belegdaten am Beleg; re-lesen-015), still open: a picture differing from
/// the data, until a person confirmed or corrected the Belegdaten after it; a handwritten amount,
/// until a person answered who changed it and why. A new reading by a program never lifts them:
/// the readings since the last one a person sent count together.
async fn person_hold(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<Error>, Error> {
    let rows: Vec<(i64, bool, Value)> = sqlx::query_as(
        "select e.log_seq, coalesce((select c.actor->>'kind' = 'human' from command_log c where c.seq = e.log_seq), false),
                e.payload->'outcome'
           from event e where e.type = 'beleg.reading_outcome' and e.payload->>'beleg_id' = $1::text order by e.seq",
    )
    .bind(beleg)
    .fetch_all(ctx.db())
    .await?;
    let from = rows.iter().rposition(|r| r.1).unwrap_or(0);
    let (mut image, mut hand) = (None, false);
    for (seq, _, o) in &rows[from..] {
        let Ok(o) = serde_json::from_value::<ReadingOutcome>(o.clone()) else {
            continue;
        };
        let flags: &[ReadingFlag] = match &o {
            ReadingOutcome::Flagged { flags } => flags,
            ReadingOutcome::Question(q) => &q.flags,
            _ => &[],
        };
        if flags.iter().any(|f| f.code == FlagCode::ImagePartDiffers) {
            image = Some(*seq);
        }
        hand |= handwritten_amount(&o);
    }
    if let Some(seq) = image
        && !checked_after_reading(ctx, beleg, seq).await?
    {
        return Ok(Some(match structured_tax(ctx, beleg).await? {
            Some(_) => hold_image_part(),
            None => hold_check(),
        }));
    }
    Ok((hand && handwritten_open(ctx, beleg).await?).then(hold_handwritten))
}

/// What the structured part of an E-Rechnung shows: the most Vorsteuer a Buchung of it carries
/// (Abschnitt 14.4 Abs. 3, 14c.1 Abs. 4a Satz 4 UStAE; kb hinweise-beim-lesen-eines-belegs.md,
/// "Bildteil").
#[derive(Clone, Debug, PartialEq)]
pub struct StructuredTax {
    /// The sum of the tax rows (BT-117), in the currency of the invoice.
    pub tax: Betrag,
    pub rows: usize,
    /// None: euro.
    pub currency: Option<String>,
    /// BT-111 with BT-6 EUR.
    pub euro_total: Option<Betrag>,
    pub supply: NaiveDate,
}

impl StructuredTax {
    /// None: no ceiling, the file is no E-Rechnung (another profile, a format error) or the supply
    /// lies before 2025.
    pub fn of(is_e_invoice: bool, f: &Felder) -> Option<Self> {
        let supply = f.leistungsdatum.as_ref().or(f.belegdatum.as_ref())?.wert;
        let rows: Vec<Betrag> = f.zeilen.iter().filter_map(|z| Some(z.steuer.as_ref()?.wert)).collect();
        (is_e_invoice && supply >= NaiveDate::from_ymd_opt(2025, 1, 1).expect("day")).then(|| Self {
            tax: rows.iter().sum(),
            rows: rows.len(),
            currency: f.waehrung.as_ref().map(|w| w.wert.clone()).filter(|w| w != "EUR"),
            euro_total: f.tax_total_euro.as_ref().map(|x| x.wert),
            supply,
        })
    }

    /// A cent per tax row is rounding of the conversion, no excess (a value of the product).
    fn rounding(&self) -> Betrag {
        Betrag::new(i64::try_from(self.rows).unwrap_or(1), 2)
    }

    /// The ceiling in euro and the most a Buchung may carry: in a foreign currency converted with
    /// the rate of the Beleg (§ 16 Abs. 6 Satz 1 UStG). BT-111 never replaces that rate; lower by
    /// more than the rounding it is the ceiling itself, higher it changes nothing.
    pub fn ceiling_euro(&self, rate: Option<Betrag>) -> Option<(Betrag, Betrag)> {
        if self.currency.is_none() {
            return Some((self.tax, self.tax));
        }
        let c = crate::ausgaben::umrechnen(self.tax, rate?);
        Some(match self.euro_total {
            Some(e) if e < c - self.rounding() => (e, e),
            _ => (c, c + self.rounding()),
        })
    }

    /// Whether `tax`, captured in the currency of the invoice, is more than it shows (no rate: the
    /// Belegdaten are checked all the same).
    pub fn exceeded_in_currency(&self, tax: Betrag) -> bool {
        tax > self.tax + self.rounding()
    }
}

async fn structured_tax(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<StructuredTax>, Error> {
    let felder: Option<Value> = sqlx::query_scalar(
        "select d.felder from belegdaten d where d.beleg_id = $1 and d.quelle = 'struktur'
           and (select e.payload->'e_invoice'->>'is_e_invoice' from event e where e.type = $2
                 and e.payload->>'beleg_id' = $1::text order by e.seq desc limit 1) = 'true'
         order by d.erfasst_am desc, d.nr desc limit 1",
    )
    .bind(beleg)
    .bind(crate::eingang::E_INVOICE_EVENT)
    .fetch_optional(ctx.db())
    .await?;
    Ok(felder
        .and_then(|f| serde_json::from_value::<Felder>(f).ok())
        .and_then(|f| StructuredTax::of(true, &f)))
}

/// Refuses a Buchung with more Vorsteuer from an invoice than the structured part of the
/// E-Rechnungen it cites shows, whoever sends it (re-lesen-016); less is allowed, never raised. An
/// invoice in a foreign currency is compared in euro with the rate of the capture `erfassung` (the
/// month of the supply, of an earlier payment; re-lesen-018); without a rate nothing is booked.
/// Several Belege: no ceiling when another invoice among them is no E-Rechnung (it caps nothing, kb
/// hinweise-beim-lesen-eines-belegs.md, "Bildteil", Geltungsbereich); lines of buchung.post that
/// name their Beleg are held against it alone (journal::manuell).
pub(crate) async fn vorsteuer_ceiling(
    ctx: &mut Ctx,
    belege: &[Uuid],
    erfassung: Option<&Value>,
    vorsteuer: Betrag,
) -> Result<(), Error> {
    if vorsteuer <= Betrag::ZERO {
        return Ok(());
    }
    if belege.len() > 1 && other_invoice(ctx, belege).await? {
        return Ok(());
    }
    let (mut ceiling, mut most) = (Betrag::ZERO, Betrag::ZERO);
    let mut any = false;
    for b in belege {
        let Some(t) = structured_tax(ctx, *b).await? else {
            continue;
        };
        any = true;
        let mut rate = None;
        if let Some(w) = &t.currency {
            let month = rate_month(erfassung, t.supply);
            let Some(k) = crate::waehrung::finden(ctx, w, month).await? else {
                return Err(crate::validation(
                    format!("there is no exchange rate for {w} in {}; the Vorsteuer of this invoice cannot be converted", month.format("%Y-%m")),
                    format!("Für {w} im {} gibt es keinen Umrechnungskurs; die Vorsteuer dieser Rechnung lässt sich nicht umrechnen.", crate::DE.monat(month)),
                )
                .next("Enter the rate of the official publication (exchange_rate.record), or capture the Beleg in its currency: it then waits for the rate.")
                .next_de("Trag den Kurs der amtlichen Veröffentlichung ein oder erfasse den Beleg in seiner Währung: Er wartet dann auf den Kurs."));
            };
            rate = Some(k.kurs);
        }
        let (c, m) = t
            .ceiling_euro(rate)
            .ok_or_else(|| crate::internal("ceiling without a rate"))?;
        ceiling += c;
        most += m;
    }
    if !any || vorsteuer <= most {
        return Ok(());
    }
    Err(ceiling_exceeded(vorsteuer, ceiling, None))
}

/// Whether one of the Belege is an invoice that is no E-Rechnung: its data say so (an invoice, a
/// Kleinbetragsrechnung, a Fahrausweis, a contract, a Bewirtung receipt), or it is the contract of a
/// recurring expense. A copy of one of the E-Rechnungen (same number) is not, nor an unread file: a
/// file that nobody read as an invoice lifts no ceiling.
async fn other_invoice(ctx: &mut Ctx, belege: &[Uuid]) -> Result<bool, Error> {
    let mut numbers = vec![];
    let mut others = vec![];
    for b in belege {
        let f = crate::eingang::verlauf(ctx, *b)
            .await?
            .into_iter()
            .next()
            .map(|d| d.felder);
        let number = f
            .as_ref()
            .and_then(|f| f.rechnungsnummer.as_ref())
            .map(|n| n.wert.trim().to_lowercase());
        if structured_tax(ctx, *b).await?.is_some() {
            numbers.extend(number);
            continue;
        }
        let contract: bool = sqlx::query_scalar(
            "select exists(select 1 from fixkosten where vertrag_beleg_id = $1)
                and not exists(select 1 from beleg where id = $1 and eigenbeleg is not null)",
        )
        .bind(b)
        .fetch_one(ctx.db())
        .await?;
        let invoice = matches!(
            f.and_then(|f| f.belegart).map(|b| b.wert),
            Some(
                Belegart::Rechnung
                    | Belegart::Kleinbetragsrechnung
                    | Belegart::Fahrausweis
                    | Belegart::Vertrag
                    | Belegart::BewirtungBeleg
            )
        );
        if invoice || contract {
            others.push(number);
        }
    }
    Ok(others.iter().any(|n| n.as_ref().is_none_or(|n| !numbers.contains(n))))
}

/// The first day of the month whose rate converts the invoice (ausgaben::kursmonat): as captured,
/// else as its structured part says.
fn rate_month(erfassung: Option<&Value>, supply: NaiveDate) -> NaiveDate {
    let e = erfassung.and_then(|e| serde_json::from_value::<crate::erfassung::Erfassung>(e.clone()).ok());
    let supply = e.as_ref().and_then(|e| e.belegdaten.leistungsdatum).unwrap_or(supply);
    let paid = e.and_then(|e| e.paid_on_capture().then_some(e.belegdaten.belegdatum)?);
    crate::ausgaben::monat(paid.filter(|p| *p < supply).unwrap_or(supply))
}

/// The same check in the currency of the invoice, for a capture that waits for its rate: refuses
/// captured tax above what the structured part shows.
pub(crate) async fn ceiling_in_currency(ctx: &mut Ctx, beleg: Uuid, currency: &str, tax: Betrag) -> Result<(), Error> {
    match structured_tax(ctx, beleg).await? {
        Some(t) if t.currency.as_deref() == Some(currency) && t.exceeded_in_currency(tax) => {
            Err(ceiling_exceeded(tax, t.tax, Some(currency)))
        }
        _ => Ok(()),
    }
}

fn ceiling_exceeded(vorsteuer: Betrag, max: Betrag, currency: Option<&str>) -> Error {
    let de = |b: Betrag| match currency {
        Some(w) => crate::DE.eur(b).replace('€', w),
        None => crate::DE.eur(b),
    };
    crate::validation(
        format!("{vorsteuer} Vorsteuer is more than the structured part of the invoice shows ({max}); Vorsteuer is deductible only from that part"),
        format!(
            "{} Vorsteuer ist mehr, als der strukturierte Teil der Rechnung ausweist ({}); nur daraus ist Vorsteuer abziehbar.",
            de(vorsteuer),
            de(max)
        ),
    )
    .next(format!("Ask the issuer for a corrected invoice, or capture the amounts of the structured part (at most {max} Vorsteuer)."))
    .next_de(format!("Fordere beim Aussteller eine berichtigte Rechnung an oder erfasse die Beträge des strukturierten Teils (höchstens {} Vorsteuer).", de(max)))
}

/// The warning when an answer would book a capture `flag_hold` holds.
pub const HELD_BY_READING: (&str, &str) = (
    "Your answer is kept; the Beleg is not booked yet because a point of its reading is open (see its Hinweise).",
    "Deine Antwort ist gespeichert; gebucht wird der Beleg noch nicht, weil ein Punkt seines Lesens offen ist (siehe seine Hinweise).",
);

/// The refusals of `flag_hold`, worded about the case (D-262).
fn hold_check() -> Error {
    crate::validation(
        "the reading of this Beleg left a point that decides how it is booked (see its Hinweise); it is booked only after you checked it",
        "Beim Lesen dieses Belegs ist ein Punkt offen geblieben, der entscheidet, wie er gebucht wird (siehe seine Hinweise); gebucht wird er erst, wenn du ihn geprüft hast.",
    )
    .next("Check the Beleg against its Hinweise and confirm or correct its Belegdaten (beleg_data.correct); then book it.")
    .next_de("Prüfe den Beleg anhand seiner Hinweise und bestätige oder korrigiere seine Belegdaten; dann buche ihn.")
}

fn hold_image_part() -> Error {
    crate::validation(
        "the picture of this E-Rechnung differs from its structured part, which leads; it is booked only after a person checked its Belegdaten",
        "Das Bild dieser E-Rechnung weicht von ihrem strukturierten Teil ab; der strukturierte Teil geht vor. Gebucht wird sie erst, wenn eine Person ihre Belegdaten geprüft hat.",
    )
    .next("Confirm the Belegdaten or correct them to the structured part (beleg_data.correct); if the picture is right, ask the issuer for a corrected invoice.")
    .next_de("Bestätige die Belegdaten oder korrigiere sie nach dem strukturierten Teil; stimmt das Bild, fordere beim Aussteller eine berichtigte Rechnung an.")
}

fn hold_tax_shown() -> Error {
    crate::validation(
        "this invoice shows German tax its issuer may not be entitled to show: it is no Vorsteuer until it is clear who owes the tax",
        "Diese Rechnung weist deutsche Steuer aus, die der Aussteller womöglich nicht ausweisen darf: Sie ist keine Vorsteuer, solange nicht feststeht, wer die Steuer schuldet.",
    )
    .next("Answer the open question of this case (what was purchased, where the issuer sits), or choose the Kategorie under which you owe the tax as the recipient.")
    .next_de("Beantworte die offene Rückfrage dieses Vorgangs (was bezogen wurde, wo der Aussteller sitzt), oder wähle die Kategorie, unter der du als Leistungsempfänger die Steuer schuldest.")
}

fn hold_handwritten() -> Error {
    crate::validation(
        "an amount on this Beleg was changed by hand: which amount counts depends on who changed it and why",
        "Ein Betrag auf diesem Beleg wurde von Hand geändert: Welcher Betrag gilt, hängt davon ab, wer ihn geändert hat und warum.",
    )
    .next("Answer the open question of this case: who changed the amount and why.")
    .next_de("Beantworte die offene Rückfrage dieses Vorgangs: wer den Betrag geändert hat und warum.")
}

fn hold_tip_recipient() -> Error {
    crate::validation(
        "with the printed tip this bill exceeds the limit of a Kleinbetragsrechnung and names no recipient; a name you enter does not put it on the bill",
        "Mit dem gedruckten Trinkgeld liegt diese Rechnung über der Grenze der Kleinbetragsrechnung und nennt keinen Empfänger; ein eingetragener Name steht damit nicht auf der Rechnung.",
    )
    .next("Answer the open question of this case: is your name on the bill?")
    .next_de("Beantworte die offene Rückfrage dieses Vorgangs: Steht euer Name auf der Rechnung?")
}

fn hold_tip_not_on_invoice() -> Error {
    crate::validation(
        "your name is not on this bill: no Vorsteuer and no deductible expense until the restaurant corrected it",
        "Euer Name steht nicht auf dieser Rechnung: keine Vorsteuer und kein Abzug, bis der Bewirtungsbetrieb sie berichtigt hat.",
    )
    .next("Book it with wait_for_amendment and ask for a corrected bill; when it is there, record it with its Beleg (incoming_invoice.receive_amendment, berichtigung_beleg_id).")
    .next_de("Buche sie mit „auf die berichtigte Rechnung warten“ und fordere eine berichtigte Rechnung an; ist sie da, erfasse die Berichtigung mit ihrem Beleg.")
}

fn hold_may_not_show() -> Error {
    crate::validation(
        "you answered that the issuer may not show tax: he owes it, and it is no Vorsteuer",
        "Du hast geantwortet, dass der Aussteller keine Steuer ausweisen durfte: Er schuldet sie, und sie ist keine Vorsteuer.",
    )
    .next("Book the gross amount without Vorsteuer (Steuerschlüssel VST_KEINE) and ask the issuer for a corrected invoice without tax.")
    .next_de("Buche den Bruttobetrag ohne Vorsteuer und fordere beim Aussteller eine berichtigte Rechnung ohne Steuer an.")
}

fn hold_paid() -> Error {
    crate::validation(
        "the Beleg shows that it is paid and shows German tax you owe as the recipient: whether the base is the net amount or the amount paid depends on whether the tax shown is refunded, and Decuma does not determine it",
        "Der Beleg zeigt, dass er bezahlt ist, und weist deutsche Steuer aus, die du als Leistungsempfänger schuldest: Ob die Bemessungsgrundlage der Nettobetrag oder der gezahlte Betrag ist, hängt davon ab, ob die ausgewiesene Steuer erstattet wird, und Decuma bestimmt das nicht.",
    )
    .next("If the invoice is not paid yet, capture it with paid: noch_offen. If the issuer refunds the tax shown, capture his corrected invoice without German tax. Otherwise file the Voranmeldung of this period by hand in Mein ELSTER and record it here as filed elsewhere.")
    .next_de("Ist die Rechnung noch nicht bezahlt, erfasse sie als noch offen. Erstattet der Aussteller die ausgewiesene Steuer, erfasse seine berichtigte Rechnung ohne deutsche Steuer. Sonst gib die Voranmeldung dieses Zeitraums von Hand in Mein ELSTER ab und erfasse sie hier als extern abgegeben.")
}

/// What a booking of a Beleg shows the gate: a capture, or the rows of a Buchung posted by hand
/// that names the Beleg as evidence (buchung.post `belege`).
pub(crate) enum Booking<'a> {
    Capture(&'a crate::erfassung::Erfassung),
    Manual {
        datum: NaiveDate,
        zeilen: &'a [crate::journal::ZeileEingabe],
    },
}

/// What the gate reads from a booking: the rule of each taxed line (a capture: every line; by
/// hand: every keyed row), whether German tax shown on a line whose tax the recipient owes is
/// booked without stating it unpaid, whether a useful life is recorded, and whether it waits for
/// the corrected invoice.
struct Probe {
    regeln: Vec<Option<crate::regeln::SchluesselRegel>>,
    recipient_tax_not_unpaid: bool,
    useful_life: bool,
    waits: bool,
}

fn empfaenger(r: &crate::regeln::SchluesselRegel) -> bool {
    r.richtung == "eingang" && r.steuer_schuldet.as_deref() == Some("empfaenger")
}

impl Booking<'_> {
    async fn probe(&self, ctx: &mut Ctx) -> Result<Probe, Error> {
        let shown = |r: &Option<crate::regeln::SchluesselRegel>, s: Option<Betrag>| {
            r.as_ref().is_some_and(empfaenger) && s.is_some_and(|s| !s.is_zero())
        };
        Ok(match self {
            Booking::Capture(e) => {
                let regeln = match e.belegdaten.belegdatum {
                    Some(d) => crate::erfassung::zeilen_regeln(ctx, d, &e.belegdaten.zeilen).await?,
                    None => vec![None; e.belegdaten.zeilen.len()],
                };
                // A kind with one proposed useful life records it; a kind without one needs the
                // years (kb hinweise-beim-lesen-eines-belegs.md, "Nutzungsdauer: wann sie erfasst
                // ist"; re-lesen-011).
                let arten = match e.belegdaten.belegdatum {
                    Some(d) if e.belegdaten.zeilen.iter().any(|z| z.wirtschaftsgut.is_some()) => {
                        crate::regeln::version(ctx, "abschluss", "anlagearten", d)
                            .await
                            .map(|v| crate::anlage::arten(&v.inhalt))
                            .unwrap_or_default()
                    }
                    _ => vec![],
                };
                // A kind without linear AfA (land, buildings, under construction) has no useful life to choose.
                let vorgeschlagen = |k: &str| {
                    arten
                        .iter()
                        .any(|a| a.schluessel == k && (a.jahre.is_some() || a.afa != "linear"))
                };
                Probe {
                    recipient_tax_not_unpaid: e.bezahlt.is_none()
                        && e.belegdaten.zeilen.iter().zip(&regeln).any(|(z, r)| shown(r, z.steuer)),
                    regeln,
                    useful_life: e.belegdaten.zeilen.iter().any(|z| {
                        z.wirtschaftsgut.as_ref().is_some_and(|w| {
                            w.restnutzungsdauer.is_some()
                                || w.useful_life_years.is_some_and(|j| j > 0)
                                || w.art.as_deref().is_some_and(vorgeschlagen)
                        })
                    }),
                    waits: e.auf_berichtigung_warten,
                }
            }
            Booking::Manual { datum, zeilen } => {
                let (_, alle) = crate::regeln::schluessel(ctx, *datum).await?;
                let keyed: Vec<_> = zeilen
                    .iter()
                    .filter_map(|z| {
                        let k = z.steuerschluessel.as_ref()?;
                        Some((alle.iter().find(|r| &r.schluessel == k).cloned(), z.steuer))
                    })
                    .collect();
                Probe {
                    recipient_tax_not_unpaid: keyed.iter().any(|(r, s)| shown(r, *s)),
                    regeln: keyed.into_iter().map(|(r, _)| r).collect(),
                    useful_life: false,
                    waits: false,
                }
            }
        })
    }
}

/// Whether `beleg` is the own Beleg of the Buchung `korrigiert` and was last read before it was
/// posted: then a correction of it is the person's own act on a Beleg booked already, and its
/// reading holds nothing again. Another Beleg, or one read again since, passes the gate.
async fn own_and_read_before(ctx: &mut Ctx, beleg: Uuid, korrigiert: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from buchung_beleg bb where bb.buchung_id = $2 and bb.beleg_id = $1)
           and coalesce((select max(e.seq) from event e where e.type = 'beleg.reading_outcome' and e.payload->>'beleg_id' = $1::text), 0)
             < coalesce((select min(e.seq) from event e where e.type = 'buchung.posted' and e.payload->>'buchung_id' = $2::text), 0)",
    )
    .bind(beleg)
    .bind(korrigiert)
    .fetch_one(ctx.db())
    .await?)
}

/// The one gate every booking of a Beleg passes (erfassung::erfassen, also the captures a
/// question's answer books and the replacement of a correction; journal::manuell for each Beleg
/// it names): while a gating flag of the Beleg's last reading is unresolved, the booking is
/// refused (ADR 0039), whoever sends it and whatever Vorschlag it replays. A correction
/// (`korrigiert`) passes only for the corrected Buchung's own Beleg read before it was posted.
/// - image_part_differs: until a person checked the Belegdaten (beleg_data.correct by a person after
///   the reading); a handwritten amount: until a person answered who changed it and why
///   (person_hold; kb hinweise-beim-lesen-eines-belegs.md, re-lesen-007, -015).
/// - tax_shown_without_basis: answered "issuer may not show tax", no Vorsteuer from the invoice;
///   while the question on who owes the tax is not answered with the issuer owing it (Kennzahl 66),
///   only lines whose tax the recipient owes (RC_*, IGE_*) pass:
///   no Vorsteuer of the issuer (§ 15 Abs. 1 Satz 1 Nr. 1 UStG, Abschnitt 15.2 Abs. 1 Satz 2
///   UStAE) and no line without tax that drops the reverse charge (kb umsatzsteuer/reverse-
///   charge-eingangsleistungen.md, "Rückfragen bei einer Rechnung aus dem Ausland": without an
///   answer to the first question the product does not book; kb kleinunternehmer-19-ustg.md,
///   "Folgen für die Software" 5). With already_paid and the tax shown on a line whose tax the
///   recipient owes, the base is open while paid and not refunded (kb, "Offene Punkte"; catalog
///   ustva-rc-falscher-ausweis-001): refused unless the capture states it unpaid.
/// - invoice_to_request, description_too_vague: only the Vorsteuer, until the person chose deduct
///   anyway (not offered without invoice character), wait for the invoice or without Vorsteuer for
///   good (kb buchfuehrung/belegfunktion-und-
///   aufbewahrung.md, "Warten auf eine berichtigte Eingangsrechnung", Regel 1); after wait or
///   without, no Vorsteuer from the invoice unless the capture waits.
/// - useful_life_choice: until the capture records the useful life: a kind with one proposed
///   useful life, the years for a kind without one, or the remaining useful life of a part.
/// - a program: what only a person confirms (kategorie_vorschlag::held_for_person).
/// - an invoice that should have been an e-invoice (rechnungspruefung::at_reading, its question):
///   no Vorsteuer from the invoice before the answer; after wait or without, only while the
///   capture waits (BMF vom 15.10.2024, Rn. 56 to 59).
/// - a Beleg only the name of the natural person the Mandant is connects with the business
///   (`own_name_only`): a program's booking needs her confirmation.
pub(crate) async fn flag_hold(
    ctx: &mut Ctx,
    beleg: Uuid,
    booking: Booking<'_>,
    korrigiert: Option<Uuid>,
) -> Result<Option<Error>, Error> {
    if !by_person(ctx) {
        let captured = match &booking {
            Booking::Capture(e) => Some(e.belegdaten.felder()),
            Booking::Manual { .. } => None,
        };
        let rules = booking.probe(ctx).await?.regeln;
        if let Some(halt) =
            crate::kategorie_vorschlag::held_for_person(ctx, beleg, &rules, captured, korrigiert).await?
        {
            return Ok(Some(halt));
        }
    }
    let recipient = match &booking {
        Booking::Capture(e) => e.belegdaten.empfaenger.as_deref(),
        Booking::Manual { .. } => None,
    };
    if !by_person(ctx)
        && own_name_only(ctx, beleg, recipient).await?
        && !matches!(korrigiert, Some(k) if own_and_read_before(ctx, beleg, k).await?)
    {
        return Ok(Some(hold_own_name()));
    }
    // Also for a correction: what is booked without the name is not corrected to a deduction by typing it.
    if let Some((answer, day)) = tip_recipient(ctx, beleg).await? {
        let p = booking.probe(ctx).await?;
        let vorsteuer = p.regeln.iter().flatten().any(|r| r.vorsteuer_aus_rechnung());
        let received =
            matches!(&booking, Booking::Capture(e) if e.berichtigung_zugang.is_some() && e.berichtigung_zugang == day);
        match answer.as_deref() {
            Some(NAME_ON_INVOICE) => {}
            Some(NAME_NOT_ON_INVOICE) if p.waits => {}
            // Never back to the day of the bill, which named no recipient (Abschnitt 15.2a Abs. 7 Satz 17 UStAE).
            Some(CORRECTED_DOCUMENT) if received || !vorsteuer => {}
            Some(CORRECTED_DOCUMENT) => {
                return Ok(Some(
                    crate::validation(
                        "the Vorsteuer of a corrected bill counts from the day the correction arrived",
                        "Die Vorsteuer einer berichtigten Rechnung zählt ab dem Tag, an dem die Berichtigung da war.",
                    )
                    .next("Capture it with amendment_received_on.")
                    .next_de("Erfasse sie mit dem Zugang der Berichtigung."),
                ));
            }
            Some(_) => return Ok(Some(hold_tip_not_on_invoice())),
            None => return Ok(Some(hold_tip_recipient())),
        }
    }
    let flags = stored_flags(ctx, beleg).await?;
    let e_invoice = e_invoice_answer(ctx, beleg).await?;
    let person = person_hold(ctx, beleg).await?;
    if !flags.iter().any(|c| flag_gates(*c)) && e_invoice.is_none() && person.is_none() {
        return Ok(None);
    }
    if let Some(k) = korrigiert
        && own_and_read_before(ctx, beleg, k).await?
    {
        return Ok(None);
    }
    let p = booking.probe(ctx).await?;
    let vorsteuer = p.regeln.iter().flatten().any(|r| r.vorsteuer_aus_rechnung());
    match e_invoice.as_ref().map(Option::as_deref) {
        Some(None) if vorsteuer => return Ok(Some(hold_e_invoice())),
        Some(Some(WAIT_FOR_AMENDMENT | WITHOUT_VORSTEUER)) if vorsteuer && !p.waits => {
            return Ok(Some(hold_defect_answered()));
        }
        _ => {}
    }
    if person.is_some() {
        return Ok(person);
    }
    if flags.contains(&FlagCode::TaxShownWithoutBasis) {
        if flags.contains(&FlagCode::AlreadyPaid) && p.recipient_tax_not_unpaid {
            return Ok(Some(hold_paid()));
        }
        use crate::kategorie_vorschlag as kv;
        let nur_empfaenger = !p.regeln.is_empty() && p.regeln.iter().all(|r| r.as_ref().is_some_and(empfaenger));
        match kv::steuerschuld_answer(ctx, beleg).await?.as_deref() {
            Some(a) if kv::ISSUER_OWES_ANSWERS.contains(&a) => {}
            // § 14c Abs. 1 UStG, Abschnitt 15.2 Abs. 1 Satz 2 UStAE: never Vorsteuer from it.
            Some(kv::ISSUER_MAY_NOT_SHOW_TAX) if vorsteuer => return Ok(Some(hold_may_not_show())),
            Some(kv::ISSUER_MAY_NOT_SHOW_TAX) => {}
            _ if !nur_empfaenger => return Ok(Some(hold_tax_shown())),
            _ => {}
        }
    }
    if flags
        .iter()
        .any(|c| matches!(c, FlagCode::InvoiceToRequest | FlagCode::DescriptionTooVague))
    {
        // Only the Vorsteuer is held, not the expense: the document stays a Beleg (§ 15 Abs. 1
        // Satz 1 Nr. 1 Satz 2, § 14 Abs. 4 Satz 1 Nr. 5 UStG; kb buchfuehrung/hinweise-beim-lesen-
        // eines-belegs.md, re-lesen-006): booked without Vorsteuer it passes before the answer.
        match defect_answer(ctx, beleg).await?.as_deref() {
            None if vorsteuer => return Ok(Some(hold_defect())),
            None => {}
            // No invoice character: never "deduct anyway" (re-lesen-009), whatever was stored.
            Some(DEDUCT) if flags.contains(&FlagCode::InvoiceToRequest) && vorsteuer => {
                return Ok(Some(hold_defect_answered()));
            }
            Some(DEDUCT) => {}
            Some(_) if vorsteuer && !p.waits => return Ok(Some(hold_defect_answered())),
            Some(_) => {}
        }
    }
    if flags.contains(&FlagCode::UsefulLifeChoice) && !p.useful_life {
        return Ok(Some(hold_useful_life()));
    }
    Ok(None)
}

/// Whether nothing but the name of the natural person the Mandant is connects the Beleg with the
/// business (OwnSigns::name_only), in any record of its Belegdaten or in the capture: a program that
/// corrects or leaves out the recipient releases nothing.
async fn own_name_only(ctx: &mut Ctx, beleg: Uuid, recipient: Option<&str>) -> Result<bool, Error> {
    let natural: bool = sqlx::query_scalar(
        "select exists(select 1 from mandant where mandant_id = $1 and mandantenart = 'natuerliche_person')",
    )
    .bind(ctx.target.id())
    .fetch_one(ctx.db())
    .await?;
    if !natural {
        return Ok(false);
    }
    let own = crate::rechnungspruefung::own_signs(ctx).await?;
    let mut read: Vec<(Option<String>, Option<String>)> = crate::eingang::verlauf(ctx, beleg)
        .await?
        .into_iter()
        .map(|d| {
            let wert = |x: Option<Feld<String>>| x.map(|x| x.wert);
            (wert(d.felder.empfaenger), wert(d.felder.recipient_ust_idnr))
        })
        .collect();
    let number = read.first().and_then(|r| r.1.clone());
    read.push((recipient.map(String::from), number));
    Ok(read
        .iter()
        .any(|(name, number)| name.as_ref().is_some_and(|n| own.name_only(n, number.as_deref()))))
}

/// `needs_human`: a Regel's booking waits as a confirmation, another program hands it to the person.
fn hold_own_name() -> Error {
    Error::new(
        decuma_commands::Code::NeedsHuman,
        "only your own name connects this Beleg with the business: that the expense is one of the business is for you to confirm",
    )
    .de("Nur dein Name verbindet diesen Beleg mit dem Betrieb: Dass die Ausgabe betrieblich ist, bestätigst du selbst.")
    .next("A person books the proposal of this case, or the waiting confirmation of the rule.")
    .next_de("Buche den Vorschlag dieses Vorgangs selbst oder bestätige die wartende Regel.")
}

fn hold_defect() -> Error {
    crate::validation(
        "this Beleg is no complete invoice (see its Hinweise): its Vorsteuer waits for your answer to the question of this case",
        "Dieser Beleg ist keine vollständige Rechnung (siehe seine Hinweise): Seine Vorsteuer wartet auf deine Antwort auf die Rückfrage dieses Vorgangs.",
    )
    .next("Answer the open question of this case, or book the Beleg without Vorsteuer (Steuerschlüssel VST_KEINE).")
    .next_de("Beantworte die offene Rückfrage dieses Vorgangs oder buche den Beleg ohne Vorsteuer.")
}

fn hold_defect_answered() -> Error {
    crate::validation(
        "you chose to book this Beleg without its Vorsteuer: a capture with Vorsteuer from the invoice is refused",
        "Du hast gewählt, diesen Beleg ohne seine Vorsteuer zu buchen: Eine Erfassung mit Vorsteuer aus der Rechnung wird abgelehnt.",
    )
    .next("Book it without Vorsteuer (Steuerschlüssel VST_KEINE), or with wait_for_amendment until the corrected invoice arrives.")
    .next_de("Buche ihn ohne Vorsteuer oder mit „auf die berichtigte Rechnung warten“, bis die berichtigte Rechnung eingeht.")
}

fn hold_useful_life() -> Error {
    crate::validation(
        "this purchase needs a useful life, and that is your choice: it is booked only with the kind of the asset, which records it",
        "Für diese Anschaffung ist eine Nutzungsdauer zu wählen, und das entscheidest du: Gebucht wird sie nur mit der Art des Anlageguts, die sie festhält.",
    )
    .next("Capture the purchase with wirtschaftsgut and its kind (asset.kinds); for a kind without proposed years also useful_life_years; or with gehoert_zu and the remaining useful life.")
    .next_de("Erfasse die Anschaffung als Wirtschaftsgut mit seiner Art, bei einer Art ohne vorgeschlagene Nutzungsdauer auch mit den Jahren, oder, als Teil eines Anlageguts, mit dessen Restnutzungsdauer.")
}

/// The answer to the `invoice_defect` question of this Beleg's Vorgang, if given.
async fn defect_answer(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<String>, Error> {
    Ok(sqlx::query_scalar(
        "select r.antwort from beleg b join rueckfrage r on r.vorgang_id = b.vorgang_id
          where b.id = $1 and r.art = $2 and r.zustand = 'beantwortet' and r.bezug->>'invoice_defect' = 'true'
          order by r.beantwortet_am desc limit 1",
    )
    .bind(beleg)
    .bind(QUESTION)
    .fetch_optional(ctx.db())
    .await?
    .flatten())
}

/// Opens the `invoice_defect` question once per Vorgang when the reading flagged the Beleg as no
/// complete invoice: the three choices of the missing time of the supply without its input.
pub(crate) async fn open_defect_question(
    ctx: &mut Ctx,
    vorgang: Uuid,
    beleg: Uuid,
    flags: &[FlagCode],
) -> Result<(), Error> {
    if !flags
        .iter()
        .any(|c| matches!(c, FlagCode::InvoiceToRequest | FlagCode::DescriptionTooVague))
    {
        return Ok(());
    }
    let da: bool = sqlx::query_scalar(
        "select exists(select 1 from rueckfrage where vorgang_id = $1 and art = $2 and bezug->>'invoice_defect' = 'true')",
    )
    .bind(vorgang)
    .bind(QUESTION)
    .fetch_one(ctx.db())
    .await?;
    if da {
        return Ok(());
    }
    // A document without invoice character (delivery note, pro forma) gives no Vorsteuer: only wait
    // or without (§ 14 Abs. 1 Satz 1, § 15 Abs. 1 Satz 1 Nr. 1 Satz 2 UStG; Abschnitt 14.1 Abs. 1
    // Satz 5 UStAE; re-lesen-009). A vague description keeps all three ways (re-lesen-008).
    let ohne_rechnung = flags.contains(&FlagCode::InvoiceToRequest);
    let mut c = vec![
        choice(
            DEDUCT,
            "Deduct the Vorsteuer anyway (your responsibility)",
            "Vorsteuer trotzdem abziehen (deine Verantwortung)",
            vec![],
        ),
        choice(
            WAIT_FOR_AMENDMENT,
            if ohne_rechnung {
                "Wait for the invoice"
            } else {
                "Wait for a corrected invoice"
            },
            if ohne_rechnung {
                "Auf die Rechnung warten"
            } else {
                "Auf eine berichtigte Rechnung warten"
            },
            vec![],
        ),
        choice(
            WITHOUT_VORSTEUER,
            "Book without Vorsteuer for good",
            "Endgültig ohne Vorsteuer buchen",
            vec![],
        ),
    ];
    if ohne_rechnung {
        c.remove(0);
    }
    let codes: Vec<&str> = c.iter().map(|x| x.code.as_str()).collect();
    let mut bezug = choices_bezug(&c, None, None);
    bezug["frage_en"] = json!("This Beleg is no complete invoice (see its Hinweise). How do you want to book it?");
    bezug["frage_de"] =
        json!("Dieser Beleg ist keine vollständige Rechnung (siehe seine Hinweise). Wie willst du ihn buchen?");
    bezug["beleg_id"] = json!(beleg);
    bezug["invoice_defect"] = json!(true);
    crate::eingang::rueckfrage_anlegen(ctx, vorgang, QUESTION, &codes, bezug).await?;
    Ok(())
}

/// Opens the question on an invoice that should have been an e-invoice (rechnungspruefung::
/// at_reading): wait for the e-invoice, the way of Rn. 58 or 59, or without Vorsteuer (kb
/// accounting/e-rechnung.md, "Vorsteuerabzug bei falschem Format"; BMF vom 15.10.2024, Rn. 56 to 59).
pub(crate) async fn open_e_invoice_question(ctx: &mut Ctx, vorgang: Uuid, beleg: Uuid) -> Result<(), Error> {
    let c = vec![
        choice(
            WAIT_FOR_AMENDMENT,
            "Request the e-invoice and wait for it (booked without Vorsteuer until it arrives)",
            "E-Rechnung anfordern und auf sie warten (bis dahin ohne Vorsteuer gebucht)",
            vec![],
        ),
        choice(
            "objektiver_nachweis",
            "Deduct the Vorsteuer: its material conditions are proven otherwise (Rn. 58)",
            "Vorsteuer abziehen: Die Voraussetzungen des Abzugs sind anders nachgewiesen (Rn. 58)",
            vec![],
        ),
        choice(
            "uebergangsregel_angenommen",
            "Deduct the Vorsteuer: I could assume the issuer may still send another invoice (Rn. 59)",
            "Vorsteuer abziehen: Ich konnte annehmen, dass der Aussteller noch eine andere Rechnung schicken darf (Rn. 59)",
            vec![],
        ),
        choice(
            WITHOUT_VORSTEUER,
            "Book without Vorsteuer for good",
            "Endgültig ohne Vorsteuer buchen",
            vec![],
        ),
    ];
    let codes: Vec<&str> = c.iter().map(|x| x.code.as_str()).collect();
    let mut bezug = choices_bezug(&c, None, None);
    bezug["frage_en"] =
        json!("This invoice is no e-invoice although the issuer had to send one. How do you want to book it?");
    bezug["frage_de"] = json!(
        "Diese Rechnung ist keine E-Rechnung, obwohl der Aussteller eine schicken musste. Wie willst du sie buchen?"
    );
    bezug["beleg_id"] = json!(beleg);
    bezug[crate::rechnungspruefung::E_INVOICE_REQUIRED] = json!(true);
    crate::eingang::rueckfrage_anlegen(ctx, vorgang, QUESTION, &codes, bezug).await?;
    Ok(())
}

/// The e-invoice question of this Beleg: None when it has none, else its answer once given.
async fn e_invoice_answer(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<Option<String>>, Error> {
    Ok(sqlx::query_scalar(
        "select r.antwort from rueckfrage r where r.art = $2 and r.bezug->>'beleg_id' = $1::text and r.bezug->>$3 = 'true'
          order by r.erstellt_am desc limit 1",
    )
    .bind(beleg)
    .bind(QUESTION)
    .bind(crate::rechnungspruefung::E_INVOICE_REQUIRED)
    .fetch_optional(ctx.db())
    .await?)
}

fn hold_e_invoice() -> Error {
    crate::validation(
        "this invoice is no e-invoice although the issuer had to send one: in principle it gives no Vorsteuer, and the question of this case is open",
        "Diese Rechnung ist keine E-Rechnung, obwohl der Aussteller eine schicken musste: Dem Grunde nach gibt sie keinen Vorsteuerabzug, und die Rückfrage dieses Vorgangs ist offen.",
    )
    .next("Answer the open question of this case: wait for the e-invoice, name the way the Vorsteuer rests on (Rn. 58 or 59), or book without Vorsteuer.")
    .next_de("Beantworte die offene Rückfrage dieses Vorgangs: auf die E-Rechnung warten, den Weg des Vorsteuerabzugs nennen (Rn. 58 oder 59) oder ohne Vorsteuer buchen.")
}

/// A Hinweis shown with a Beleg: a flag of the reading or a finding of the checks.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Hint {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub text: String,
}

fn flag_text(c: FlagCode) -> (&'static str, &'static str) {
    match c {
        FlagCode::ImagePartDiffers => (
            "The picture of the invoice differs from its data; check the difference.",
            "Das Bild der Rechnung weicht von ihren Daten ab; prüfe die Abweichung.",
        ),
        FlagCode::TaxShownWithoutBasis => (
            "The Beleg shows a tax amount the issuer may not be entitled to show; check the tax shown.",
            "Der Beleg weist eine Steuer aus, die der Aussteller womöglich nicht ausweisen darf; prüfe den Steuerausweis.",
        ),
        FlagCode::UsefulLifeChoice => (
            "This purchase needs a useful life; that is your choice.",
            "Für diese Anschaffung ist eine Nutzungsdauer zu wählen; das entscheidest du.",
        ),
        FlagCode::DescriptionTooVague => (
            "The Beleg describes the service only vaguely; check whether the description suffices.",
            "Der Beleg bezeichnet die Leistung nur ungenau; prüfe, ob die Bezeichnung reicht.",
        ),
        FlagCode::AlreadyPaid => (
            "The Beleg shows that it is paid already.",
            "Der Beleg zeigt, dass er schon bezahlt ist.",
        ),
        FlagCode::HandwrittenAddition => (
            "The Beleg carries a handwritten addition; check it.",
            "Auf dem Beleg steht eine handschriftliche Ergänzung; prüfe sie.",
        ),
        FlagCode::InvoiceToRequest => (
            "This Beleg is no invoice; request the invoice from the issuer.",
            "Dieser Beleg ist keine Rechnung; fordere die Rechnung beim Aussteller an.",
        ),
    }
}

pub(crate) fn code_of<T: Serialize>(c: &T) -> String {
    serde_json::to_value(c)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

/// The Hinweise of a Beleg: the flags of its reading, then the findings on its current fields.
pub fn hints(outcome: Option<&ReadingOutcome>, f: Option<&Felder>, findings: &[Finding], s: Sprache) -> Vec<Hint> {
    let flags = match outcome {
        Some(ReadingOutcome::Flagged { flags }) => flags.as_slice(),
        Some(ReadingOutcome::Question(q)) => q.flags.as_slice(),
        _ => &[],
    };
    let mut h: Vec<Hint> = flags
        .iter()
        .map(|f| {
            let (en, de) = flag_text(f.code);
            Hint {
                code: code_of(&f.code),
                field: f.field.clone(),
                text: s.pick(en, de).into(),
            }
        })
        .collect();
    // The missing time of the supply of an invoice above the limit stays pointed out after any
    // answer (kb belegfunktion-und-aufbewahrung.md, "Tag der Leistung, wenn der Beleg keinen
    // nennt", Regel 5).
    if let Some(ReadingOutcome::Question(q)) = outcome
        && q.kind == QuestionKind::MissingSupplyDate
        && !matches!(
            f.and_then(|f| f.belegart.as_ref()).map(|b| b.wert),
            Some(Belegart::Kleinbetragsrechnung | Belegart::Fahrausweis)
        )
    {
        h.push(Hint {
            code: "supply_date_missing".into(),
            field: Some("leistungsdatum".into()),
            text: s.pick(SUPPLY_DATE_WARNING.0, SUPPLY_DATE_WARNING.1).into(),
        });
    }
    // "As printed" is the month; its last day is computed (kb, "Tag der Leistung", Nummer 3a).
    if let Some((f, t)) = f.and_then(|f| Some((f, crate::supply_date::supply_time(f)?)))
        && t.printed_last_day().is_none()
        && f.leistungsdatum.as_ref().is_some_and(|d| d.wert == t.to)
    {
        let text = f.supply_text.as_ref().map(|x| x.wert.clone());
        let month = text.clone().unwrap_or_else(|| t.from.format("%Y-%m").to_string());
        let month_de = text.unwrap_or_else(|| crate::DE.monat(t.from));
        h.push(Hint {
            code: "supply_month_printed".into(),
            field: Some("leistungsdatum".into()),
            text: s
                .pick(
                    &format!(
                        "The Beleg names the month ({month}); {} is computed as its last day.",
                        t.to
                    ),
                    &format!(
                        "Der Beleg nennt den Monat ({month_de}); der {} ist als letzter Tag berechnet.",
                        crate::DE.tag(t.to)
                    ),
                )
                .into(),
        });
    }
    if let Some(f) = f.filter(|f| crate::supply_date::planned(f))
        && f.leistungsdatum.is_some()
    {
        h.push(Hint {
            code: "supply_planned".into(),
            field: Some("leistungsdatum".into()),
            text: s
                .pick(
                    "The Beleg bills before the supply: the time of the supply is the planned one.",
                    "Der Beleg rechnet vor der Leistung ab: Der Leistungszeitpunkt ist der vorgesehene.",
                )
                .into(),
        });
    }
    h.extend(findings.iter().filter(|f| f.code != FindingCode::KindByTotal).map(|f| {
        let (en, de) = f.code.text();
        Hint {
            code: f.code.as_str().into(),
            field: f.fields.first().cloned(),
            text: s.pick(en, de).into(),
        }
    }));
    h
}

/// The context of the checks for Belegdaten `f` of the Mandant of `ctx`.
pub async fn check_context(ctx: &mut Ctx, f: &Felder) -> Result<CheckContext, Error> {
    let tag = crate::rechnungspruefung::pruef_tag(f, ctx.heute());
    let rates = match crate::regeln::schluessel(ctx, tag).await {
        Ok((_, s)) => s.into_iter().filter_map(|k| k.satz).collect(),
        Err(e) if e.code == decuma_commands::Code::Validation => vec![],
        Err(e) => return Err(e),
    };
    let ust_formats = crate::partner::ustid_formate(ctx).await?;
    let known_issuers: Vec<String> = sqlx::query_scalar("select name from geschaeftspartner")
        .fetch_all(ctx.db())
        .await?;
    let own = crate::rechnungspruefung::own_signs(ctx).await?;
    // A natural person issues its invoices under its own name, with or without a Betrieb: never an
    // expense with Vorsteuer (kb, "Natürliche Person als Mandant", own invoice at the issuer).
    let mut mandant_names = own.names;
    mandant_names.push(own.display_name);
    for (p, betriebe) in &own.natural {
        mandant_names.push(p.clone());
        mandant_names.extend(betriebe.iter().flat_map(|b| [format!("{p} {b}"), format!("{b} {p}")]));
    }
    let bewirtung_food_rate = match crate::regeln::kategorien(ctx, tag).await {
        Ok((_, k)) => k
            .iter()
            .find(|k| k.schluessel == "bewirtung")
            .and_then(|k| k.rueckfrage_einziger_satz.first())
            .and_then(|f| f.satz.parse().ok()),
        Err(e) if e.code == decuma_commands::Code::Validation => None,
        Err(e) => return Err(e),
    };
    let small_invoice_limit = crate::rechnungspruefung::kleinbetrag_grenze(ctx, tag).await.ok();
    Ok(CheckContext {
        small_invoice_limit,
        bewirtung_food_rate,
        today: ctx.heute(),
        rates,
        ust_formats,
        known_issuers,
        mandant_names,
        mandant_ust_idnr: own.ust_idnr,
        max_age_days: MAX_AGE_DAYS,
        max_supply_gap_days: MAX_SUPPLY_GAP_DAYS,
    })
}

/// What the reading port may know about the Mandant (decuma_ports::MandantContext): its
/// Kleinunternehmer status today, its own names and USt-IdNr.
pub(crate) async fn mandant_context(ctx: &mut Ctx) -> Result<decuma_ports::MandantContext, Error> {
    let heute = ctx.heute();
    let kleinunternehmer = crate::regeln::status(ctx, heute).await?.kleinunternehmer;
    let own = crate::rechnungspruefung::own_signs(ctx).await?;
    let mut names = own.names;
    if !names.contains(&own.display_name) {
        names.push(own.display_name);
    }
    names.dedup();
    Ok(decuma_ports::MandantContext {
        kleinunternehmer,
        names,
        ust_idnr: own.ust_idnr,
    })
}

/// Whether a person sends this call. A reading hold exists so that a person checks the Beleg (kb
/// buchfuehrung/hinweise-beim-lesen-eines-belegs.md, table, "Was den Beleg freigibt": "Person
/// bestätigt oder berichtigt die Belegdaten"; ADR 0039): a correction by an Agent, an
/// API-Schlüssel, a Regel or the installation is applied to the data but releases no reading hold,
/// whatever the approval policy lets that Actor write alone; nor does its new reading of the Beleg
/// (beleg.read_again, eingang::mit_port_lesen), nor its answer to the question on a handwritten
/// amount. Answers to the other questions follow the policy.
/// A decision on the facts of the Beleg stands as the person's: a person, or a key she let decide for
/// her (D-414).
pub(crate) fn by_person(ctx: &Ctx) -> bool {
    ctx.decides_as_person()
}

pub(crate) fn hold_needs_person(ctx: &mut Ctx) {
    ctx.warn(
        "hold_needs_person",
        "The correction is saved; the Beleg stays held until a person checks it (see its Hinweise) and confirms or corrects its Belegdaten.",
        "Die Korrektur ist gespeichert; der Beleg bleibt angehalten, bis eine Person ihn anhand seiner Hinweise geprüft und seine Belegdaten bestätigt oder korrigiert hat.",
    );
}

/// The reading holds after a logged correction of the Belegdaten (beleg_data.correct), released
/// only by a person (`by_person`):
/// - a picture differing from the data: settled by the correction itself (`person_hold`, read by
///   flag_hold), a handwritten amount by the person's answer; here only the warning while open.
/// - a dish at 19 percent: a correction that shows the flagged position is no dish lifts the hold
///   (kb umsatzsteuer/bewirtung-und-gemischt-genutzte-kosten.md, "Ergebnis", Erfassung von Hand;
///   GoBD Rz. 111; catalog re-lesen-014): the check runs again on the corrected record (`f`, the
///   kind of Beleg as before when the correction names none).
pub(crate) async fn holds_after_correction(
    ctx: &mut Ctx,
    beleg: Uuid,
    f: &Felder,
    belegart: Option<crate::eingang::Feld<Belegart>>,
) -> Result<(), Error> {
    if !by_person(ctx) && person_hold(ctx, beleg).await?.is_some() {
        hold_needs_person(ctx);
    }
    let code = FindingCode::BewirtungFoodStandardRate.as_str();
    let held: Option<(Uuid, Option<serde_json::Value>)> =
        sqlx::query_as("select v.id, v.held from beleg b join vorgang v on v.id = b.vorgang_id where b.id = $1")
            .bind(beleg)
            .fetch_optional(ctx.db())
            .await?;
    let Some((v, Some(held))) = held else { return Ok(()) };
    let held: Vec<String> = serde_json::from_value(held).unwrap_or_default();
    if !held.iter().any(|h| h == code) {
        return Ok(());
    }
    let mut pruef = f.clone();
    pruef.belegart = pruef.belegart.or(belegart);
    if findings(ctx, &pruef)
        .await?
        .iter()
        .any(|x| x.code == FindingCode::BewirtungFoodStandardRate)
    {
        return Ok(());
    }
    if !by_person(ctx) {
        hold_needs_person(ctx);
        return Ok(());
    }
    let rest: Vec<String> = held.into_iter().filter(|h| h != code).collect();
    crate::eingang::set_held(ctx, v, &rest).await?;
    if rest.is_empty() {
        ctx.emit("case.ready", serde_json::json!({ "vorgang_id": v, "beleg_id": beleg }));
    }
    Ok(())
}

/// The findings on Belegdaten `f` now.
pub(crate) async fn findings(ctx: &mut Ctx, f: &Felder) -> Result<Vec<Finding>, Error> {
    let c = check_context(ctx, f).await?;
    Ok(reading_checks(f, &c))
}

/// Applies the checks to Belegdaten about to be written: marks the fields, warns each code
/// (for the caller's log), and returns the codes that hold the case for the person.
pub(crate) async fn apply(ctx: &mut Ctx, f: &mut Felder) -> Result<(Vec<String>, bool), Error> {
    let found = findings(ctx, f).await?;
    mark(f, &found);
    for x in &found {
        let (en, de) = x.code.text();
        ctx.warn(x.code.as_str(), en, de);
    }
    let mut held: Vec<String> = found
        .iter()
        .filter(|x| x.code.gates())
        .map(|x| x.code.as_str().to_string())
        .collect();
    held.dedup();
    Ok((
        held,
        found.iter().any(|x| {
            matches!(
                x.code,
                FindingCode::IssuerIsMandant | FindingCode::DunningNotice | FindingCode::CreditNote
            )
        }),
    ))
}

/// One answer of a question whose answers are choices: its code, its text, and the inputs it
/// takes (every input of the chosen answer is required).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Choice {
    pub code: String,
    pub text_de: String,
    pub text_en: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<ChoiceInput>,
}

/// A value the person gives with a choice (`question.answer` `inputs`, keyed by `field`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChoiceInput {
    /// The Belegdaten field the value is written to (`leistungsdatum`, `zeilen.1.kategorie`), or
    /// the name of the input (`buchung_id`, `reason`).
    pub field: String,
    pub input: ChoiceInputKind,
    /// The value to prefill; it holds only once the person answers with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<String>,
    /// For `choice`: the values to choose from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<decuma_ports::QuestionOption>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChoiceInputKind {
    /// YYYY-MM-DD.
    Date,
    Text,
    /// One of `options`.
    Choice,
    /// The id of a record (a Buchung).
    Id,
}

/// A question whose answers are choices, as the open layer defines it for its kind: the choices,
/// a note on the proposal, and a warning that stays at the Beleg after any answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Choices {
    pub question: (&'static str, &'static str),
    pub choices: Vec<Choice>,
    pub note: Option<(&'static str, &'static str)>,
    pub warning: Option<(&'static str, &'static str)>,
}

fn choice(code: &str, en: &str, de: &str, inputs: Vec<ChoiceInput>) -> Choice {
    Choice {
        code: code.into(),
        text_de: de.into(),
        text_en: en.into(),
        inputs,
    }
}

/// The answer codes of `missing_supply_date`.
pub const DEDUCT: &str = "deduct";
pub const WAIT_FOR_AMENDMENT: &str = "wait_for_amendment";
pub const WITHOUT_VORSTEUER: &str = "without_vorsteuer";

/// The warning of an invoice above the small-amount limit without a time of the supply.
pub const SUPPLY_DATE_WARNING: (&str, &str) = (
    "§ 14 Abs. 4 Satz 1 Nr. 6 UStG: time of the supply. The invoice names no time of the supply.",
    "§ 14 Abs. 4 Satz 1 Nr. 6 UStG: Zeitpunkt der Leistung. Die Rechnung nennt keinen Zeitpunkt der Leistung.",
);

/// The question of kind `missing_supply_date` (kb buchfuehrung/belegfunktion-und-aufbewahrung.md,
/// "Tag der Leistung, wenn der Beleg keinen nennt", Regel 4 and 5; "Warten auf eine berichtigte
/// Eingangsrechnung", Regel 1). A Kleinbetragsrechnung or a Fahrausweis need not name the day
/// (§§ 33, 34 UStDV): the day only, with the Belegdatum as proposal, no warning (Regel 4). Above
/// the limit the three choices, the day inside "deduct" with the note that the proposal holds
/// only for a supply in the month of the Belegdatum (Abschnitt 15.2a Abs. 1a Satz 8 UStAE), and
/// the warning that stays (Regel 5). None without a Belegdatum.
pub fn supply_date_choices(f: &Felder, grenze: Betrag) -> Option<Choices> {
    let datum = f.belegdatum.as_ref()?.wert;
    // The month without its year (Nummer 3a; catalog re-eingang-042): the month is asked, its year is
    // never completed silently.
    // ponytail: whether such a Beleg lacks a required detail is open, so no warning and no waiting.
    if let Some((from, _)) = crate::supply_date::open_month(f) {
        return Some(Choices {
            question: (
                "The Beleg names the month of the supply without its year. Which month was it?",
                "Der Beleg nennt den Monat der Leistung ohne Jahr. Welcher Monat war es?",
            ),
            choices: vec![choice(
                DEDUCT,
                "Confirm the month of the supply",
                "Monat der Leistung bestätigen",
                vec![ChoiceInput {
                    field: "supply_period".into(),
                    input: ChoiceInputKind::Text,
                    proposal: Some(from.format("%Y-%m").to_string()),
                    options: vec![],
                }],
            )],
            note: None,
            warning: None,
        });
    }
    let q = crate::supply_date::question(datum, f.belegart.as_ref().map(|x| x.wert), f.brutto_gesamt(), grenze);
    // Only the end of a period is stated: that day (kb Nummer 1c); only its beginning: none.
    let proposal = match (&f.supply_from, &f.supply_to) {
        (None, Some(end)) => Some(end.wert),
        (Some(_), None) => None,
        _ => Some(q.proposal),
    };
    let tag = ChoiceInput {
        field: "leistungsdatum".into(),
        input: ChoiceInputKind::Date,
        proposal: proposal.map(|p| p.to_string()),
        options: vec![],
    };
    if !q.only_same_month {
        return Some(Choices {
            question: ("When was the service performed?", "Wann wurde die Leistung erbracht?"),
            choices: vec![choice(
                DEDUCT,
                "Confirm the day of the supply",
                "Tag der Leistung bestätigen",
                vec![tag],
            )],
            note: None,
            warning: None,
        });
    }
    Some(Choices {
        question: (
            "No time of the supply was found on the pages of the invoice. How do you want to book it?",
            "Auf den Seiten der Rechnung wurde kein Zeitpunkt der Leistung gefunden. Wie willst du sie buchen?",
        ),
        choices: vec![
            choice(DEDUCT, "Deduct the Vorsteuer", "Vorsteuer abziehen", vec![tag]),
            choice(
                WAIT_FOR_AMENDMENT,
                "Wait for a corrected invoice",
                "Auf eine berichtigte Rechnung warten",
                vec![],
            ),
            choice(
                WITHOUT_VORSTEUER,
                "Book without Vorsteuer for good",
                "Endgültig ohne Vorsteuer buchen",
                vec![],
            ),
        ],
        note: Some((
            "The proposal holds only when the service was performed in the month of the invoice date.",
            "Der Vorschlag gilt nur, wenn die Leistung im Monat des Belegdatums erbracht wurde.",
        )),
        warning: Some(SUPPLY_DATE_WARNING),
    })
}

/// The revenue Kategorie of each line of an invoice the Mandant issued itself (an uploaded own
/// invoice is income, never an expense): the domestic Kategorie of the rate the invoice shows
/// (19 or 7 Prozent, § 12 UStG), for a Kleinunternehmer without tax the tax-free one (§ 19 Abs. 1
/// UStG). Any other line (no rate, 0 Prozent of a non-Kleinunternehmer: an export, an EU supply,
/// a tax-free turnover) decides where the amount is declared: None, the person captures it.
pub fn income_categories(f: &Felder, kleinunternehmer: bool) -> Option<Vec<String>> {
    if f.zeilen.is_empty() {
        return None;
    }
    f.zeilen
        .iter()
        .map(|z| {
            let satz = z.steuersatz.as_ref().map(|s| s.wert.normalize().to_string());
            match (kleinunternehmer, satz.as_deref()) {
                (true, None | Some("0")) => Some("erloes_kleinunternehmer".to_string()),
                (false, Some("19")) => Some("erloes_inland_19".to_string()),
                (false, Some("7")) => Some("erloes_inland_7".to_string()),
                _ => None,
            }
        })
        .collect()
}

/// Books every line of a capture without Vorsteuer: the gross amount is the expense.
pub fn without_vorsteuer(e: &mut crate::erfassung::Erfassung) {
    e.belegdaten.zeilen.iter_mut().for_each(line_without_vorsteuer);
}

/// Books one line without Vorsteuer: the gross amount is the expense.
pub fn line_without_vorsteuer(z: &mut crate::erfassung::ZeileErfassung) {
    z.brutto = z.brutto.or_else(|| {
        let net = z.netto?;
        let tax = z
            .steuer
            .or_else(|| Some(crate::regeln::steuer_aus_netto(net, z.steuersatz?)))?;
        Some(net + tax)
    });
    (z.netto, z.steuer, z.steuersatz) = (None, None, None);
    z.steuerschluessel = Some(crate::regeln::VST_KEINE.into());
}

/// The answer codes of "Ist das ein Beleg?" (decuma docs, process 1a: a document that is no
/// invoice is kept as an attachment to a Buchung, or closed as not relevant with a reason).
pub const KEEP_AS_ATTACHMENT: &str = "keep_as_attachment";
pub const CLOSE_NOT_RELEVANT: &str = "close_not_relevant";
pub const IS_A_BELEG: &str = "is_a_beleg";

pub fn not_a_beleg_choices() -> Vec<Choice> {
    let input = |field: &str, input| ChoiceInput {
        field: field.into(),
        input,
        proposal: None,
        options: vec![],
    };
    vec![
        choice(
            KEEP_AS_ATTACHMENT,
            "Keep it as an attachment to a Buchung",
            "Als Anhang zu einer Buchung behalten",
            vec![input("buchung_id", ChoiceInputKind::Id)],
        ),
        choice(
            CLOSE_NOT_RELEVANT,
            "Close it as not relevant",
            "Als nicht relevant erledigen",
            vec![input("reason", ChoiceInputKind::Text)],
        ),
        choice(IS_A_BELEG, "It is a Beleg after all", "Doch, das ist ein Beleg", vec![]),
    ]
}

/// The bezug of a Rückfrage with choices.
fn choices_bezug(c: &[Choice], note: Option<(&str, &str)>, warning: Option<(&str, &str)>) -> Value {
    json!({
        "choices": c,
        "antwort_texte_de": c.iter().map(|x| (x.code.clone(), json!(x.text_de))).collect::<serde_json::Map<_, _>>(),
        "antwort_texte_en": c.iter().map(|x| (x.code.clone(), json!(x.text_en))).collect::<serde_json::Map<_, _>>(),
        "note_en": note.map(|n| n.0), "note_de": note.map(|n| n.1),
        "warning_en": warning.map(|w| w.0), "warning_de": warning.map(|w| w.1),
    })
}

/// Checks the inputs of an answer against the choices of its Rückfrage (`bezug.choices`): every
/// input of the chosen answer is given and fits its kind, no other input is given.
pub fn check_inputs(
    bezug: &Value,
    antwort: &str,
    inputs: &std::collections::BTreeMap<String, String>,
) -> Result<(), Error> {
    let choices: Vec<Choice> = serde_json::from_value(bezug["choices"].clone()).unwrap_or_default();
    let wanted = choices
        .iter()
        .find(|c| c.code == antwort)
        .map(|c| c.inputs.clone())
        .unwrap_or_default();
    let refuse = |en: String, de: String| Err(crate::validation(en, de));
    if let Some(k) = inputs.keys().find(|k| !wanted.iter().any(|w| &w.field == *k)) {
        return refuse(
            format!("{antwort} takes no input {k}"),
            format!("Die Antwort {antwort} nimmt keine Angabe {k}."),
        );
    }
    for w in &wanted {
        let v = inputs.get(&w.field).map(|v| v.trim()).unwrap_or_default();
        let ok = match w.input {
            ChoiceInputKind::Date => v.parse::<NaiveDate>().is_ok(),
            ChoiceInputKind::Text => !v.is_empty(),
            ChoiceInputKind::Choice => w.options.iter().any(|o| o.key == v),
            ChoiceInputKind::Id => v.parse::<Uuid>().is_ok(),
        };
        if !ok {
            return refuse(
                format!("{antwort} needs {} ({:?}) in inputs", w.field, w.input).to_lowercase(),
                format!(
                    "Zur Antwort {antwort} fehlt die Angabe {} oder sie passt nicht.",
                    w.field
                ),
            );
        }
    }
    Ok(())
}

/// The sentence of a reading question, by its kind.
pub(crate) fn question_text(k: QuestionKind) -> (&'static str, &'static str) {
    match k {
        QuestionKind::SupplyDate => ("When was the service performed?", "Wann wurde die Leistung erbracht?"),
        QuestionKind::TaxAmount => (
            "Which tax amount does the Beleg show?",
            "Welchen Steuerbetrag weist der Beleg aus?",
        ),
        QuestionKind::Category => ("What was this expense for?", "Wofür war diese Ausgabe?"),
        QuestionKind::AssetKind => ("What was purchased?", "Was wurde angeschafft?"),
        QuestionKind::Hospitality => (
            "Whom did you host, and on what occasion?",
            "Wen hast du bewirtet, und aus welchem Anlass?",
        ),
        QuestionKind::DocumentKind => ("What kind of Beleg is this?", "Was für ein Beleg ist das?"),
        QuestionKind::MissingSupplyDate => ("When was the service performed?", "Wann wurde die Leistung erbracht?"),
        QuestionKind::OtherRecipient => (
            "The invoice does not name you as recipient. Which applies?",
            "Die Rechnung nennt nicht dich als Empfänger. Was trifft zu?",
        ),
        QuestionKind::IssueDate => (
            "On which day was the Beleg issued?",
            "An welchem Tag wurde der Beleg ausgestellt?",
        ),
    }
}

/// What decides the result of the readings of a date (kb buchfuehrung/belegfunktion-und-
/// aufbewahrung.md, "Datum, dessen Lesart der Beleg nicht festlegt", Nummer 2 and 3).
#[derive(Clone, Debug)]
pub struct DateFacts {
    /// The day the Beleg was there at the latest (its inbox in Decuma): there is no invoice before
    /// it is issued, so a reading of the Belegdatum after that day is none (Nummer 2).
    pub received: Option<NaiveDate>,
    /// The recipient owes the tax: it arises with the invoice, at the latest at the end of the month
    /// after the supply (§ 13b Abs. 2 UStG; Kennzahl 67 in the same period).
    pub recipient_owes: bool,
    /// Vorsteuer can arise from the Beleg: in the period of the later of supply and invoice (§ 15
    /// Abs. 1 Satz 1 Nr. 1 UStG).
    pub vorsteuer: bool,
    /// The Voranmeldungszeitraum (`monat`, `quartal`, `befreit`).
    pub vaz: String,
    /// The amounts are in another currency: the month of the supply decides the rate (§ 16 Abs. 6
    /// Satz 1 UStG).
    pub foreign: bool,
    /// The Mandant issued the Beleg and owes its tax under Sollversteuerung: it arises with the
    /// supply (§ 13 Abs. 1 Nr. 1 Buchst. a UStG), the Belegdatum standing in for a day of the supply
    /// the invoice does not name (kb "Eigene Rechnung als Beleg", Nummer 8).
    pub own_tax: bool,
    /// The month the Wirtschaftsjahr begins with: the Buchung is dated with the Belegdatum, so its
    /// Wirtschaftsjahr is a result too (Nummer 3).
    pub wj_monat: u32,
}

/// One reading of a date and what follows from it.
#[derive(Clone, Debug, PartialEq)]
pub struct DateReading {
    pub day: NaiveDate,
    /// The period of the tax (`2026-03`, `2026-Q1`), or the year when no tax follows from the Beleg.
    pub period: String,
    /// The month of the exchange rate, for amounts in another currency.
    pub rate_month: Option<String>,
    /// The day the tax counts on.
    pub tax_day: NaiveDate,
    /// The Wirtschaftsjahr of the Buchung (named by the year of its Stichtag).
    pub wirtschaftsjahr: i32,
}

/// What a date read in doubt comes to.
#[derive(Clone, Debug, PartialEq)]
pub enum DateDoubt {
    /// No question: `assumed` when both readings give the same result (Nummer 4; the read day is
    /// kept), else the only reading possible (Nummer 2).
    Settled { day: NaiveDate, assumed: bool },
    /// The question with each reading and its result, nothing proposed (Nummer 5); one reading only
    /// when the doubt is not about the order of day and month (then it is the proposal).
    Ask(Vec<DateReading>),
}

/// The readings of a day: also the one with day and month swapped when both are at most 12 and
/// differ (Nummer 1); the read one first. The reading port reads a date in digits by the issuer's
/// country (month first for an address in the United States, else day first) and marks it
/// `bitte_pruefen` unless the Beleg fixes the order itself (Nummer 2).
pub fn readings(d: NaiveDate) -> Vec<NaiveDate> {
    let mut r = vec![d];
    if d.day() <= 12
        && d.day() != d.month()
        && let Some(x) = NaiveDate::from_ymd_opt(d.year(), d.day(), d.month())
    {
        r.push(x);
    }
    r
}

/// The result of a Belegdatum with a day of the supply (Nummer 3): the period of the tax and the
/// month of the rate. Not compared: a Geschäftsjahr that is not the calendar year, a Frist.
pub fn date_result(belegdatum: NaiveDate, supply: Option<NaiveDate>, day: NaiveDate, x: &DateFacts) -> DateReading {
    let tax_day = match supply {
        // § 13b Abs. 2 for every tax the recipient owes; a service from another member
        // state (Abs. 1) does not depend on the invoice and may be asked needlessly.
        Some(s) if x.recipient_owes => belegdatum.min(
            s.with_day(1)
                .and_then(|m| m.checked_add_months(chrono::Months::new(2)))
                .and_then(|m| m.pred_opt())
                .unwrap_or(s),
        ),
        Some(s) if x.vorsteuer => belegdatum.max(s),
        Some(s) if x.own_tax => s,
        _ => belegdatum,
    };
    DateReading {
        day,
        wirtschaftsjahr: crate::sperre::wj_jahr(belegdatum, x.wj_monat),
        period: match x.recipient_owes || x.vorsteuer || x.own_tax {
            true => crate::rechnungsbesitz::kennung(&x.vaz, tax_day),
            false => tax_day.year().to_string(),
        },
        rate_month: x
            .foreign
            .then(|| supply.unwrap_or(belegdatum).format("%Y-%m").to_string()),
        tax_day,
    }
}

/// Why a date is in doubt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    No,
    /// The reader marked it: the Beleg does not fix the order of day and month (Nummer 1).
    Order,
    /// A check of the reading named it (`date_out_of_range`): the date as read is asked, without
    /// the reading with day and month swapped.
    Other,
}

/// The doubt on a date as the reading left it (Nummer 1 and 7): the reader's mark is the order's;
/// a check's mark (`date_out_of_range`), or a Belegdatum after the day the Beleg was there
/// (`received`, given for the Belegdatum of a first reading only: a Leistungsdatum after it is not
/// doubtful), is another doubt. A reader's mark on a day that reads one way (day over 12) is no
/// order doubt: the field stays for a look, as any field marked by the reader.
pub fn doubt_of(day: NaiveDate, reader: bool, check: bool, received: Option<NaiveDate>) -> Doubt {
    match (
        reader && readings(day).len() > 1,
        check || received.is_some_and(|r| day > r),
    ) {
        (true, _) => Doubt::Order,
        (false, true) => Doubt::Other,
        (false, false) => Doubt::No,
    }
}

/// The readings of a date by its doubt.
fn readings_of(d: NaiveDate, k: Doubt) -> Vec<NaiveDate> {
    match k {
        Doubt::Order => readings(d),
        _ => vec![d],
    }
}

/// The Belegdatum and the day of the supply, each with its doubt, worked through: the field it is
/// about (the Belegdatum first) and what it comes to; None when neither is in doubt.
pub fn date_doubt(
    belegdatum: (NaiveDate, Doubt),
    supply: Option<(NaiveDate, Doubt)>,
    x: &DateFacts,
) -> Option<(&'static str, DateDoubt)> {
    let ((b, b_doubt), s_doubt) = (belegdatum, supply.map_or(Doubt::No, |s| s.1));
    let field = match (b_doubt, s_doubt) {
        (Doubt::No, Doubt::No) => return None,
        (Doubt::No, _) => "leistungsdatum",
        _ => "belegdatum",
    };
    let all_b = readings_of(b, b_doubt);
    let fitting: Vec<NaiveDate> = all_b
        .iter()
        .copied()
        .filter(|d| x.received.is_none_or(|r| *d <= r))
        .collect();
    // Every reading after the day the Beleg was there: in doubt whatever the result (Nummer 7).
    let none_fits = fitting.is_empty() && x.received.is_some();
    let bs = if fitting.is_empty() { all_b.clone() } else { fitting };
    let ss: Vec<Option<NaiveDate>> = match supply {
        Some((s, k)) => readings_of(s, k).into_iter().map(Some).collect(),
        None => vec![None],
    };
    let (all, mine): (usize, Vec<DateReading>) = match field {
        "belegdatum" => (all_b.len(), bs.iter().map(|d| date_result(*d, ss[0], *d, x)).collect()),
        _ => (
            ss.len(),
            ss.iter()
                .flatten()
                .map(|d| date_result(bs[0], Some(*d), *d, x))
                .collect(),
        ),
    };
    if all == 1 || (field == "belegdatum" && none_fits) {
        return Some((field, DateDoubt::Ask(mine)));
    }
    if let [one] = mine.as_slice() {
        return Some((
            field,
            DateDoubt::Settled {
                day: one.day,
                assumed: false,
            },
        ));
    }
    let result = |r: &DateReading| (r.period.clone(), r.rate_month.clone(), r.wirtschaftsjahr);
    let first = result(&mine[0]);
    let same = bs
        .iter()
        .flat_map(|b| ss.iter().map(move |s| (*b, *s)))
        .all(|(b, s)| result(&date_result(b, s, b, x)) == first);
    Some((
        field,
        match same {
            true => DateDoubt::Settled {
                day: mine[0].day,
                assumed: true,
            },
            false => DateDoubt::Ask(mine),
        },
    ))
}

/// The question on a date of the Beleg, with the time its tax holds the Voranmeldung from.
#[derive(Clone, Debug)]
pub struct DateAsk {
    pub question: ReadingQuestion,
    /// The tax is the Mandant's own (§ 13b UStG): the Voranmeldung of the earliest period of the
    /// readings is held until the answer (Nummer 5).
    pub holds_from: Option<NaiveDate>,
}

/// The day the Voranmeldung is held from while a date is asked: the earliest period of the
/// readings, when the tax is the Mandant's own (Nummer 5); Vorsteuer alone is in no Voranmeldung
/// until the answer.
pub fn holds_from(r: &[DateReading], x: &DateFacts) -> Option<NaiveDate> {
    r.iter()
        .map(|r| r.tax_day)
        .min()
        .filter(|_| x.recipient_owes || x.own_tax)
}

/// The mark of [`DateAsk::holds_from`] in the bezug of the question.
pub const DATE_HOLDS_FROM: &str = "date_holds_from";

/// What the date step of a case did: the question to open, and the note for the record of a date
/// settled without one (kb Nummer 4: "angenommen", stored with the record).
#[derive(Clone, Debug, Default)]
pub struct DateStep {
    pub ask: Option<DateAsk>,
    pub note: Option<String>,
}

/// The bezug key of a question of the date step: the number of readings it offers (0 for a
/// Belegdatum the Beleg does not show).
pub const DATE_READINGS: &str = "date_readings";

/// The open question of the date step on a Beleg, if any.
pub(crate) async fn open_date_question_of(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<(Uuid, Value)>, Error> {
    Ok(sqlx::query_as(
        "select id, bezug from rueckfrage where art = $1 and zustand = 'offen' and bezug->>'beleg_id' = $2::text
           and bezug ? $3 order by erstellt_am limit 1",
    )
    .bind(QUESTION)
    .bind(beleg)
    .bind(DATE_READINGS)
    .fetch_optional(ctx.db())
    .await?)
}

/// A program's booking of a case, or of a Beleg's case, with a question of the date step open:
/// a person answers it first (kb belegfunktion-und-aufbewahrung.md, "Datum, dessen Lesart der
/// Beleg nicht festlegt"). Every booking path asks here (captures, manual entries).
pub(crate) async fn hold_date(ctx: &mut Ctx, vorgang: Option<Uuid>, belege: &[Uuid]) -> Result<Option<Error>, Error> {
    if by_person(ctx) {
        return Ok(None);
    }
    let open: bool = sqlx::query_scalar(
        "select exists(select 1 from rueckfrage where art = $3 and zustand = 'offen' and bezug ? $4
           and (vorgang_id = $1 or vorgang_id in (select vorgang_id from beleg where id = any($2))))",
    )
    .bind(vorgang)
    .bind(belege)
    .bind(QUESTION)
    .bind(DATE_READINGS)
    .fetch_one(ctx.db())
    .await?;
    Ok(open.then(|| {
        Error::new(
            decuma_commands::Code::NeedsHuman,
            "a date of this Beleg is in doubt; a person answers its question first",
        )
        .de("Ein Datum dieses Belegs ist zweifelhaft; zuerst beantwortet ein Mensch die Frage dazu.")
        .next("Ask a person of the Mandant to look at the Beleg and answer the question on its date.")
        .next_de("Bitte eine Person, auf den Beleg zu schauen und die Frage nach dem Datum zu beantworten.")
    }))
}

/// Whether a Rückfrage is a question of the date step.
pub(crate) async fn is_date_question(ctx: &mut Ctx, rueckfrage: Uuid) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar("select coalesce(bezug ? $2, false) from rueckfrage where id = $1")
            .bind(rueckfrage)
            .bind(DATE_READINGS)
            .fetch_optional(ctx.db())
            .await?
            .unwrap_or(false),
    )
}

/// The dates the reader itself marked in doubt (`bitte_pruefen` in its answer, before the checks):
/// kept with the Event `beleg.reading_outcome` as `date_order`, only these have two readings.
pub(crate) fn reader_marks(f: &Felder) -> Vec<&'static str> {
    let marked = |x: &Option<Feld<NaiveDate>>| x.as_ref().is_some_and(|x| x.zustand == Zustand::BittePruefen);
    [
        ("belegdatum", marked(&f.belegdatum)),
        ("leistungsdatum", marked(&f.leistungsdatum)),
    ]
    .into_iter()
    .filter_map(|(k, m)| m.then_some(k))
    .collect()
}

async fn stored_reader_marks(ctx: &mut Ctx, beleg: Uuid) -> Result<(bool, bool), Error> {
    let marks: Option<Value> = sqlx::query_scalar(
        "select payload->'date_order' from event where type = 'beleg.reading_outcome' and payload->>'beleg_id' = $1::text
         order by seq desc limit 1",
    )
    .bind(beleg)
    .fetch_optional(ctx.db())
    .await?
    .flatten();
    let has = |k: &str| {
        marks
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|a| a.contains(&json!(k)))
    };
    Ok((has("belegdatum"), has("leistungsdatum")))
}

/// The date step every path of a case takes before it is concluded (a reading, a structured
/// Beleg, the answer to a question): works the dates of a Beleg that would be booked through
/// (`date_doubt`), settles in `f` what needs no question and returns the question for the rest.
/// `reader` is what the reader marked, given at a reading (then a Belegdatum after the day the
/// Beleg came in is doubtful too, Nummer 7); later the marks kept with the reading count, and a
/// date a person answered is in no doubt. Nothing while a question of the step is open (it holds
/// the case, `eingang::abschliessen`). An own invoice is worked too (Nummer 5: the Mandant owes its
/// tax); no other Beleg without a Vorschlag. An invoice without a Belegdatum is asked too (§ 14
/// Abs. 4 Satz 1 Nr. 3 UStG; GoBD Rz. 77).
pub(crate) async fn date_step(
    ctx: &mut Ctx,
    beleg: Uuid,
    f: &mut Felder,
    held: &[String],
    kein_vorschlag: bool,
    reader: Option<(bool, bool)>,
) -> Result<DateStep, Error> {
    let own = held.iter().any(|h| h == FindingCode::IssuerIsMandant.as_str());
    let art = f.belegart.as_ref().map(|b| b.wert);
    if (kein_vorschlag && !own)
        || f.zeilen.is_empty()
        || crate::eingang::keine_buchung(art)
        || open_date_question_of(ctx, beleg).await?.is_some()
    {
        return Ok(DateStep::default());
    }
    if f.belegdatum.is_none() {
        let invoice = matches!(
            art,
            Some(
                Belegart::Rechnung | Belegart::Kleinbetragsrechnung | Belegart::Fahrausweis | Belegart::BewirtungBeleg
            )
        );
        return Ok(DateStep {
            ask: invoice.then(|| DateAsk {
                question: date_question(QuestionKind::IssueDate, "belegdatum", &[]),
                holds_from: None,
            }),
            note: None,
        });
    }
    let first = reader.is_some();
    let reader = match reader {
        Some(r) => r,
        None => stored_reader_marks(ctx, beleg).await?,
    };
    let received: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("select eingang_am from beleg where id = $1")
            .bind(beleg)
            .fetch_optional(ctx.db())
            .await?;
    let received = received.map(|r| ctx.zeitzone().tag(r));
    let marked = |x: &Feld<NaiveDate>| x.zustand == Zustand::BittePruefen;
    // A date settled in this step keeps the reader's mark but is not in doubt again.
    let mut settled = (false, false);
    let doubt_b = |f: &Felder, done: bool| {
        f.belegdatum.as_ref().filter(|_| !done).map_or(Doubt::No, |b| {
            let reader = reader.0 && marked(b);
            doubt_of(b.wert, reader, marked(b) && !reader, received.filter(|_| first))
        })
    };
    let doubt_s = |f: &Felder, done: bool| {
        f.leistungsdatum.as_ref().filter(|_| !done).map_or(Doubt::No, |s| {
            let reader = reader.1 && marked(s);
            doubt_of(s.wert, reader, marked(s) && !reader, None)
        })
    };
    if doubt_b(f, false) == Doubt::No && doubt_s(f, false) == Doubt::No {
        return Ok(DateStep::default());
    }
    let tag = crate::rechnungspruefung::pruef_tag(f, ctx.heute());
    let st = crate::regeln::status(ctx, tag).await?;
    let x = DateFacts {
        received,
        recipient_owes: recipient_may_owe(ctx, f).await?,
        vorsteuer: !own && crate::supply_date::vorsteuer_possible(f, st.kleinunternehmer),
        vaz: crate::rechnungsbesitz::vaz(ctx, tag).await?,
        foreign: f.waehrung.as_ref().is_some_and(|w| w.wert != "EUR"),
        own_tax: own && !st.ist && !st.kleinunternehmer,
        wj_monat: crate::sperre::wj_monat(ctx, tag).await?,
    };
    let mut note = None;
    // Notes of the records before: a date settled there is not noted or warned about again.
    let earlier: String =
        sqlx::query_scalar("select coalesce(string_agg(begruendung, '; '), '') from belegdaten where beleg_id = $1")
            .bind(beleg)
            .fetch_one(ctx.db())
            .await?;
    // The Belegdatum first, then the day of the supply with the Belegdatum settled.
    for _ in 0..2 {
        let Some(b) = f.belegdatum.clone() else { break };
        let (kind_b, kind_s) = (doubt_b(f, settled.0), doubt_s(f, settled.1));
        // A doubt of its own on a date read without one: not booked with it (eingang::vorschlag_aus).
        if kind_b == Doubt::Other {
            f.belegdatum = Some(Feld {
                wert: b.wert,
                zustand: Zustand::BittePruefen,
            });
        }
        let supply = f.leistungsdatum.as_ref().map(|s| (s.wert, kind_s));
        let Some((field, d)) = date_doubt((b.wert, kind_b), supply, &x) else {
            break;
        };
        // Without tax from the Beleg its day of the supply decides no period: two readings of it
        // are not asked (kb "Tag der Leistung, wenn der Beleg keinen nennt", Nummer 4); a check's
        // doubt on it stays for the person to look at, without a question.
        let d = match d {
            DateDoubt::Ask(r) if field == "leistungsdatum" && !x.vorsteuer && !x.recipient_owes && !x.own_tax => {
                match kind_s {
                    Doubt::Order => DateDoubt::Settled {
                        day: r[0].day,
                        assumed: true,
                    },
                    _ => break,
                }
            }
            d => d,
        };
        match d {
            DateDoubt::Settled { day, assumed } => {
                let other = match readings(day).as_slice() {
                    [_, o] => Some(*o),
                    _ => None,
                };
                let what = if field == "belegdatum" {
                    "Belegdatum"
                } else {
                    "Leistungsdatum"
                };
                let read = settle_date(f, field, day);
                match field {
                    "belegdatum" => settled.0 = true,
                    _ => settled.1 = true,
                }
                let (en, de) = match assumed {
                    true => (
                        format!("The date {day} can be read two ways; both give the same result. Assumed: {day}."),
                        format!(
                            "Das Datum {} lässt sich zweifach lesen; beide Lesarten ergeben dasselbe. Angenommen: {}.",
                            crate::DE.tag(day),
                            crate::DE.tag(day)
                        ),
                    ),
                    false => (
                        format!("The date can be read two ways; only {day} lies before the Beleg came in."),
                        format!(
                            "Das Datum lässt sich zweifach lesen; nur der {} liegt vor dem Eingang des Belegs.",
                            crate::DE.tag(day)
                        ),
                    ),
                };
                let head = format!("{what} {}: ", crate::DE.tag(day));
                if earlier.contains(&head) {
                    continue;
                }
                ctx.warn("date_reading_settled", &en, &de);
                // Kept with the record: the reading taken and the one it was read as (Nummer 4).
                let n = format!(
                    "{head}{} (gelesen als {}{})",
                    if assumed {
                        "angenommen, beide Lesarten ergeben dasselbe"
                    } else {
                        "einzige Lesart vor dem Eingang"
                    },
                    read,
                    other.map(|o| format!(", auch lesbar als {o}")).unwrap_or_default()
                );
                note = Some(match note {
                    Some(m) => format!("{m}; {n}"),
                    None => n,
                });
            }
            DateDoubt::Ask(r) => {
                let kind = match field {
                    "belegdatum" => QuestionKind::IssueDate,
                    _ => QuestionKind::SupplyDate,
                };
                return Ok(DateStep {
                    ask: Some(DateAsk {
                        question: date_question(kind, field, &r),
                        holds_from: holds_from(&r, &x),
                    }),
                    note,
                });
            }
        }
    }
    Ok(DateStep { ask: None, note })
}

/// A date settled in both readings (Nummer 4): the day taken; a reader's mark stays for the
/// person's look, without a question or a hold (Nummer 4 settles the order, the mark is a signal
/// of its own), so no Vorschlag carries the day until a person confirms it. The day as read.
pub fn settle_date(f: &mut Felder, field: &str, day: NaiveDate) -> NaiveDate {
    let slot = match field {
        "belegdatum" => &mut f.belegdatum,
        _ => &mut f.leistungsdatum,
    };
    let read = slot.as_ref().map_or(day, |x| x.wert);
    let marked = slot.as_ref().is_some_and(|x| x.zustand == Zustand::BittePruefen);
    *slot = Some(Feld {
        wert: day,
        zustand: Zustand::Gelesen,
    });
    if field == "belegdatum" {
        follow_invoice_date(f);
    }
    let slot = match field {
        "belegdatum" => &mut f.belegdatum,
        _ => &mut f.leistungsdatum,
    };
    if marked && let Some(x) = slot {
        x.zustand = Zustand::BittePruefen;
    }
    read
}

/// A Beleg whose day of the supply is its invoice date (`supply_date_as_invoice_date`): the
/// Leistungsdatum follows the Belegdatum settled or answered (supply_date::from_reading).
pub(crate) fn follow_invoice_date(f: &mut Felder) {
    if f.supply_date_as_invoice_date.as_ref().is_some_and(|s| s.wert)
        && f.supply_period.is_none()
        && let Some(b) = &f.belegdatum
    {
        f.leistungsdatum = Some(b.clone());
    }
}

/// The question on a date: each reading with its result as an option, the read day proposed only
/// when it is the only reading; any other day can be typed in (a misprint).
fn date_question(kind: QuestionKind, field: &str, r: &[DateReading]) -> ReadingQuestion {
    let options = r
        .iter()
        .map(|x| {
            let (rate_en, rate_de) = match &x.rate_month {
                Some(m) => (format!(", rate of {m}"), format!(", Kurs des Monats {m}")),
                None => (String::new(), String::new()),
            };
            decuma_ports::QuestionOption {
                key: x.day.to_string(),
                text_de: format!("{}: Zeitraum {}{rate_de}", crate::DE.tag(x.day), x.period),
                text_en: format!("{}: period {}{rate_en}", x.day, x.period),
            }
        })
        .collect();
    ReadingQuestion {
        kind,
        field: Some(field.into()),
        proposed: match r {
            [one] => Some(one.day.to_string()),
            _ => None,
        },
        options,
        free_text: true,
        flags: vec![],
    }
}

/// Opens the question of [`date_step`] on the case.
pub(crate) async fn open_date_question(
    ctx: &mut Ctx,
    vorgang: Uuid,
    beleg: Uuid,
    a: &DateAsk,
    f: &Felder,
) -> Result<Uuid, Error> {
    let id = open_question(ctx, vorgang, beleg, &a.question, f).await?;
    sqlx::query("update rueckfrage set bezug = bezug || $2 || $3 where id = $1")
        .bind(id)
        .bind(json!({ DATE_READINGS: a.question.options.len() }))
        .bind(a.holds_from.map_or(json!({}), |d| json!({ DATE_HOLDS_FROM: d })))
        .execute(ctx.db())
        .await?;
    Ok(id)
}

/// Opens the Rückfrage of a reading question on the case.
pub(crate) async fn open_question(
    ctx: &mut Ctx,
    vorgang: Uuid,
    beleg: Uuid,
    q: &ReadingQuestion,
    f: &Felder,
) -> Result<Uuid, Error> {
    if q.kind == QuestionKind::MissingSupplyDate {
        let grenze =
            crate::rechnungspruefung::kleinbetrag_grenze(ctx, crate::rechnungspruefung::pruef_tag(f, ctx.heute()))
                .await?;
        if let Some(c) = supply_date_choices(f, grenze) {
            let codes: Vec<&str> = c.choices.iter().map(|x| x.code.as_str()).collect();
            let mut bezug = choices_bezug(&c.choices, c.note, c.warning);
            bezug["frage_en"] = json!(c.question.0);
            bezug["frage_de"] = json!(c.question.1);
            bezug["beleg_id"] = json!(beleg);
            bezug["question_kind"] = json!(q.kind);
            return crate::eingang::rueckfrage_anlegen(ctx, vorgang, QUESTION, &codes, bezug).await;
        }
    }
    let (en, de) = question_text(q.kind);
    let keys: Vec<&str> = q.options.iter().map(|o| o.key.as_str()).collect();
    let texte: serde_json::Map<String, Value> = q.options.iter().map(|o| (o.key.clone(), json!(o.text_de))).collect();
    let texte_en: serde_json::Map<String, Value> =
        q.options.iter().map(|o| (o.key.clone(), json!(o.text_en))).collect();
    let id = crate::eingang::rueckfrage_anlegen(
        ctx,
        vorgang,
        QUESTION,
        &keys,
        json!({
            "frage_de": de, "frage_en": en, "beleg_id": beleg, "question_kind": q.kind,
            "field": q.field, "free_text": q.free_text, "proposed": q.proposed,
            "antwort_texte_de": texte, "antwort_texte_en": texte_en,
        }),
    )
    .await?;
    Ok(id)
}

/// The question for the time of a supply whose tax the recipient owes and whose Beleg names none
/// (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Rechnung ohne Leistungszeitpunkt"; catalog
/// ustva-rc-ohne-zeitpunkt-001, -003): an open fact, no defect of the invoice, so nobody waits for a
/// correction. Each answer is a day, the proposal holds only once confirmed; a payment before that
/// day then moves the paid part into its period by the Abgleich.
/// A person's answer of [`IssuerAnswer`] holds for the issuer's later Belege (`issuer_answer`).
pub fn recipient_owed_day_choices(belegdatum: Option<NaiveDate>) -> Vec<Choice> {
    let day = |proposal: Option<NaiveDate>| {
        vec![ChoiceInput {
            field: "leistungsdatum".into(),
            input: ChoiceInputKind::Date,
            proposal: proposal.map(|d| d.to_string()),
            options: vec![],
        }]
    };
    vec![
        choice(
            "supplied_in_invoice_month",
            "Supplied in the month of the invoice",
            "Im Monat der Rechnung erbracht",
            day(belegdatum),
        ),
        choice(
            "section",
            "A past, running or future period: its last day",
            "Ein abgelaufener, laufender oder künftiger Zeitraum: sein letzter Tag",
            day(None),
        ),
        choice(
            "paid_in_advance",
            "Paid in advance, no period agreed: the day of the payment",
            "Im Voraus gezahlt, kein Zeitraum vereinbart: der Tag der Zahlung",
            day(None),
        ),
        choice("one_day", "Supplied on one day", "An einem Tag erbracht", day(None)),
        choice(
            IssuerAnswer::PrepaidOwnServices.code(),
            "Credit, usable only for this issuer's own services at one tax rate and not refundable at any time: the day it was credited",
            "Guthaben, nur für eigene Leistungen dieses Ausstellers zu einem Steuersatz und nicht jederzeit zurückzahlbar: der Tag der Gutschrift",
            vec![ChoiceInput {
                field: CREDITED_ON.into(),
                input: ChoiceInputKind::Date,
                proposal: belegdatum.map(|d| d.to_string()),
                options: vec![],
            }],
        ),
        choice(
            IssuerAnswer::PrepaidOther.code(),
            "Credit, also usable for other providers, tax rates or goods, or refundable at any time",
            "Guthaben, auch für andere Anbieter, Steuersätze oder Waren verwendbar oder jederzeit zurückzahlbar",
            vec![],
        ),
    ]
}

/// The mark of that question among the reading questions.
const RECIPIENT_OWED: &str = "recipient_owed";
/// The input of [`IssuerAnswer::PrepaidOwnServices`]: the day the credit was credited.
const CREDITED_ON: &str = "credited_on";
/// The mark in the bezug of an answered question: a person's answer held for the issuer, with the
/// issuer it holds for. Revoking sets `revoked_at`.
pub(crate) const ISSUER: &str = "issuer";

/// The issuer a Beleg is grouped by: its USt-IdNr., else its name.
pub(crate) fn issuer_key(f: &Felder) -> Option<String> {
    [&f.issuer_ust_idnr, &f.aussteller]
        .into_iter()
        .flatten()
        .map(|x| plain(&x.wert))
        .find(|k| !k.is_empty())
}

pub(crate) fn plain(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// What an answer for the issuer of this Beleg holds for.
async fn issuer_facts(ctx: &mut Ctx, f: &Felder) -> Result<IssuerFacts, Error> {
    let plain = |x: &Option<Feld<String>>| x.as_ref().map(|x| plain(&x.wert)).filter(|x| !x.is_empty());
    let seat = format!("{:?}", crate::kategorie_vorschlag::issuer_seat(ctx, f).await?).to_lowercase();
    let categories: std::collections::BTreeSet<String> = f
        .zeilen
        .iter()
        .filter_map(|z| z.kategorie.as_ref().map(|k| k.wert.clone()))
        .collect();
    let tag = crate::rechnungspruefung::pruef_tag(f, ctx.heute());
    let (_, kategorien) = crate::regeln::kategorien(ctx, tag).await?;
    let (_, keys) = crate::regeln::schluessel(ctx, tag).await?;
    // 46/47 counts with the supply, 84/85 with the invoice (§ 13b Abs. 1 and 2 UStG).
    let periods: std::collections::BTreeSet<String> = kategorien
        .iter()
        .filter(|k| categories.contains(&k.schluessel))
        .flat_map(|k| k.steuerschluessel.values())
        .filter_map(|k| keys.iter().find(|r| &r.schluessel == k && empfaenger(r)))
        .map(|r| r.meldezeitraum.clone())
        .collect();
    Ok(IssuerFacts {
        ust_idnr: plain(&f.issuer_ust_idnr),
        name: plain(&f.aussteller),
        treatment: if periods.is_empty() {
            seat.clone()
        } else {
            periods.into_iter().collect::<Vec<_>>().join(" ")
        },
        seat,
        categories: categories.into_iter().collect(),
    })
}

/// The standing answers of persons for issuers, with their question.
async fn standing_answers(ctx: &mut Ctx) -> Result<Vec<(Uuid, IssuerFacts, IssuerAnswer)>, Error> {
    let rows: Vec<(Uuid, Value, String)> = sqlx::query_as(
        "select id, bezug->'issuer', antwort from rueckfrage where art = $1 and zustand = 'beantwortet'
         and bezug ? 'issuer' and bezug->>'revoked_at' is null order by beantwortet_am desc, id",
    )
    .bind(QUESTION)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, facts, a)| Some((id, serde_json::from_value(facts).ok()?, IssuerAnswer::of(&a)?)))
        .collect())
}

/// Whether the tax owed is deducted in full (kb reverse-charge-eingangsleistungen.md, "Abschnitt,
/// Zahlung und offener Posten"): no Kleinunternehmer in a calendar year of the possible periods.
async fn full_deduction(ctx: &mut Ctx, invoice: NaiveDate) -> Result<bool, Error> {
    let next = invoice.checked_add_months(chrono::Months::new(1)).unwrap_or(invoice);
    for y in [invoice, next] {
        for (m, d) in [(1, 1), (12, 31)] {
            let day = NaiveDate::from_ymd_opt(y.year(), m, d).unwrap_or(y);
            if crate::regeln::status(ctx, day).await?.kleinunternehmer {
                return Ok(false);
            }
        }
    }
    Ok(!crate::regeln::status(ctx, invoice).await?.kleinunternehmer)
}

/// An earlier answer on a later Beleg: it holds, or it is asked, with that answer as the proposal.
pub(crate) enum Applied {
    Holds(IssuerAnswer),
    Ask(Option<IssuerAnswer>),
}

/// Applies the issuer's answer to a reading without a time of the supply whose tax the recipient
/// owes: the day it gives, or the hold of credit that is no supply itself.
pub(crate) async fn apply_issuer_answer(ctx: &mut Ctx, f: &mut Felder) -> Result<Applied, Error> {
    let Some(belegdatum) = f.belegdatum.clone() else {
        return Ok(Applied::Ask(None));
    };
    // The Beleg names a month of its own, without its year: asked, no earlier answer stands for it.
    if crate::supply_date::open_month(f).is_some() {
        return Ok(Applied::Ask(None));
    }
    // A Kategorie not read: the one a person always booked for the issuer, and the proposal.
    if f.zeilen.iter().all(|z| z.kategorie.is_none()) {
        let wert = |x: &Option<Feld<String>>| x.as_ref().map(|x| x.wert.clone());
        let (u, n) = (wert(&f.issuer_ust_idnr), wert(&f.aussteller));
        let booked = crate::erfassung::booked_by_person(ctx, u.as_deref(), n.as_deref()).await?;
        let categories: Vec<&str> = booked
            .iter()
            .flat_map(|v| v["rows"].as_array().into_iter().flatten())
            .filter_map(|z| z["category"].as_str())
            .collect();
        if let Some(k) = category_by_booking(&categories) {
            let mut with = f.clone();
            for z in &mut with.zeilen {
                z.kategorie = Some(Feld {
                    wert: k.clone(),
                    zustand: Zustand::BittePruefen,
                });
            }
            let applied = Box::pin(apply_issuer_answer(ctx, &mut with)).await?;
            if matches!(applied, Applied::Holds(_)) {
                *f = with;
            }
            return Ok(applied);
        }
    }
    let facts = issuer_facts(ctx, f).await?;
    let standing = standing_answers(ctx).await?;
    let pairs: Vec<_> = standing.iter().map(|(_, s, a)| (s.clone(), *a)).collect();
    let a = match remembered(&pairs, &facts, full_deduction(ctx, belegdatum.wert).await?) {
        Remembered::Holds(a) => a,
        Remembered::Proposal(a) => return Ok(Applied::Ask(Some(a))),
        Remembered::Ask => return Ok(Applied::Ask(None)),
    };
    let feld = |wert| Feld {
        wert,
        zustand: belegdatum.zustand,
    };
    if a == IssuerAnswer::PrepaidOther {
        prepaid_other_hint(ctx);
        return Ok(Applied::Holds(a));
    }
    f.leistungsdatum = a.day(belegdatum.wert, None).map(feld);
    f.prepaid_credit = a.credit().then_some(Feld {
        wert: true,
        zustand: belegdatum.zustand,
    });
    f.issuer_answer = standing
        .iter()
        .find(|(_, s, _)| s.same_matter(&facts))
        .map(|(id, _, _)| Feld {
            wert: *id,
            zustand: Zustand::Gelesen,
        });
    let (month, de) = (belegdatum.wert.format("%Y-%m"), crate::DE.monat(belegdatum.wert));
    ctx.warn(
        "supply_day_by_issuer_answer",
        &format!("No time of the supply was found on the pages; an earlier answer for this issuer applies (month {month}). issuer_answer.list shows it, issuer_answer.revoke ends it."),
        &format!("Auf den Seiten wurde kein Leistungszeitpunkt gefunden; es gilt eine frühere Antwort zu diesem Aussteller ({de}). Du kannst sie jederzeit zurücknehmen."),
    );
    Ok(Applied::Holds(a))
}

/// Credit that is no supply itself: what comes instead.
fn prepaid_other_hint(ctx: &mut Ctx) {
    ctx.warn(
        "prepaid_credit_no_supply",
        "Buying this credit is no supply: nothing is declared for it. Deliver the overview of the use of each period as a Beleg; the tax arises with the use.",
        "Der Kauf dieses Guthabens ist keine Leistung: Dafür wird nichts angemeldet. Reich die Verbrauchsübersicht je Zeitraum als Beleg ein; die Steuer entsteht mit dem Verbrauch.",
    );
}

/// A Beleg of a period whose time of the supply comes from an earlier answer for the issuer.
#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct DayByAnswer {
    pub beleg_id: Uuid,
    pub beleg_number: i64,
    pub buchung_id: Uuid,
    pub issuer: Option<String>,
    /// Absent: credit, known only to lie in the month of the invoice.
    pub leistungsdatum: Option<NaiveDate>,
    pub question_id: Uuid,
}

/// Those Belege with a line that counts from `von` to `bis` (kb, Nummer 3a: shown before the
/// Voranmeldung, where the person can change the day).
pub async fn days_by_answer(ctx: &mut Ctx, von: NaiveDate, bis: NaiveDate) -> Result<Vec<DayByAnswer>, Error> {
    type Row = (Uuid, i64, Uuid, Option<String>, Option<String>, String);
    let rows: Vec<Row> = sqlx::query_as(
        "select distinct on (g.nummer, b.id) g.id, g.nummer, b.id, d.felder->'aussteller'->>'wert', d.felder->'leistungsdatum'->>'wert',
           d.felder->'issuer_answer'->>'wert'
         from buchung b join buchung_beleg x on x.buchung_id = b.id join beleg g on g.id = x.beleg_id
         cross join lateral (select felder from belegdaten where beleg_id = g.id order by erfasst_am desc, nr desc limit 1) d
         where d.felder ? 'issuer_answer' and b.storno_von is null
           and not exists (select 1 from buchung s where s.storno_von = b.id)
           and exists (select 1 from buchungszeile l where l.buchung_id = b.id and l.meldedatum between $1 and $2)
         order by g.nummer, b.id",
    )
    .bind(von)
    .bind(bis)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            Some(DayByAnswer {
                beleg_id: r.0,
                beleg_number: r.1,
                buchung_id: r.2,
                issuer: r.3,
                leistungsdatum: r.4.and_then(|d| d.parse().ok()),
                question_id: r.5.parse().ok()?,
            })
        })
        .collect())
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IssuerAnswerId {
    pub question_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct IssuerAnswerRevoked {
    pub question_id: Uuid,
    /// The earlier Belege it was used for: they stay as they are.
    pub beleg_ids: Vec<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "IssuerAnswer")]
pub struct IssuerAnswerRow {
    /// The question it was given to: the id to revoke it by.
    pub question_id: Uuid,
    pub case_id: Uuid,
    /// The issuer as the Beleg names it.
    pub issuer: Option<String>,
    pub answer: String,
    pub answered_at: chrono::DateTime<chrono::Utc>,
    pub revoked_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct IssuerAnswers {
    pub rows: Vec<IssuerAnswerRow>,
}

pub struct IssuerAnswerList;

impl Command for IssuerAnswerList {
    const NAME: &'static str = "issuer_answer.list";
    const DESCRIPTION: &'static str = "The answers a person gave for an issuer, which apply to its later Belege until revoked (issuer_answer.revoke): the time of the supply on Belege that name none (the tax owed by the recipient), and that a line above the expense limit is an ongoing service, no asset (ongoing_service). Newest first, revoked ones included.";
    const KIND: decuma_commands::Kind = decuma_commands::Kind::Query;
    type Payload = crate::eingang::Leer;
    type Output = IssuerAnswers;
    async fn handle(_: crate::eingang::Leer, ctx: &mut Ctx) -> Result<IssuerAnswers, Error> {
        type Row = (
            Uuid,
            Uuid,
            Option<String>,
            String,
            chrono::DateTime<chrono::Utc>,
            Option<chrono::DateTime<chrono::Utc>>,
        );
        let rows: Vec<Row> = sqlx::query_as(
            "select id, vorgang_id, bezug->>'issuer_name', antwort, beantwortet_am, (bezug->>'revoked_at')::timestamptz
             from rueckfrage where zustand = 'beantwortet'
               and (art = $1 and jsonb_typeof(bezug->'issuer') = 'object'
                 or art = $2 and antwort = $3 and bezug->>'answered_by_person' = 'true')
             order by beantwortet_am desc, id",
        )
        .bind(QUESTION)
        .bind(crate::anlage::ASSET_QUESTION)
        .bind(crate::anlage::ONGOING)
        .fetch_all(ctx.db())
        .await?;
        Ok(IssuerAnswers {
            rows: rows
                .into_iter()
                .map(|r| IssuerAnswerRow {
                    question_id: r.0,
                    case_id: r.1,
                    issuer: r.2,
                    answer: r.3,
                    answered_at: r.4,
                    revoked_at: r.5,
                })
                .collect(),
        })
    }
}

pub struct IssuerAnswerRevoke;

impl Command for IssuerAnswerRevoke {
    const NAME: &'static str = "issuer_answer.revoke";
    const DESCRIPTION: &'static str = "Revoke an answer given for an issuer (question_id from issuer_answer.list): its later Belege are asked about again. What is booked stays; the result names the Belege it was used for.";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const ANHALTEN: bool = true;
    type Payload = IssuerAnswerId;
    type Output = IssuerAnswerRevoked;
    async fn handle(p: IssuerAnswerId, ctx: &mut Ctx) -> Result<IssuerAnswerRevoked, Error> {
        let n = sqlx::query(
            "update rueckfrage set bezug = bezug || jsonb_build_object('revoked_at', coalesce(bezug->>'revoked_at', $3))
             where id = $1 and zustand = 'beantwortet'
               and (art = $2 and bezug ? 'issuer' or art = $4 and antwort = $5 and bezug->>'answered_by_person' = 'true')",
        )
        .bind(p.question_id)
        .bind(QUESTION)
        .bind(ctx.now.to_rfc3339())
        .bind(crate::anlage::ASSET_QUESTION)
        .bind(crate::anlage::ONGOING)
        .execute(ctx.db())
        .await?
        .rows_affected();
        if n == 0 {
            return Err(
                crate::not_found("answer for an issuer", "Diese Antwort zu einem Aussteller")
                    .next("issuer_answer.list shows the answers that apply."),
            );
        }
        let beleg_ids = sqlx::query_scalar(
            "select distinct beleg_id from belegdaten where felder->'issuer_answer'->>'wert' = $1
             union select x::uuid from rueckfrage r, jsonb_array_elements_text(r.bezug->'used_for') x where r.id::text = $1
             order by 1",
        )
        .bind(p.question_id.to_string())
        .fetch_all(ctx.db())
        .await?;
        Ok(IssuerAnswerRevoked {
            question_id: p.question_id,
            beleg_ids,
        })
    }
}

/// Whether the recipient may owe the tax of a Beleg: no German tax shown and an issuer abroad, or a
/// line with a Kategorie whose key says so.
pub(crate) async fn recipient_may_owe(ctx: &mut Ctx, f: &Felder) -> Result<bool, Error> {
    use crate::kategorie_vorschlag::Seat;
    if crate::supply_date::vorsteuer_possible(f, false) || f.zeilen.is_empty() {
        return Ok(false);
    }
    if matches!(
        crate::kategorie_vorschlag::issuer_seat(ctx, f).await?,
        Seat::Eu | Seat::Abroad | Seat::NorthernIreland
    ) {
        return Ok(true);
    }
    let tag = crate::rechnungspruefung::pruef_tag(f, ctx.heute());
    let (Ok((_, kategorien)), Ok((_, keys))) = (
        crate::regeln::kategorien(ctx, tag).await,
        crate::regeln::schluessel(ctx, tag).await,
    ) else {
        return Ok(false);
    };
    Ok(f.zeilen
        .iter()
        .filter_map(|z| z.kategorie.as_ref())
        .filter_map(|k| kategorien.iter().find(|x| x.schluessel == k.wert))
        .flat_map(|k| k.steuerschluessel.values())
        .any(|k| keys.iter().any(|r| &r.schluessel == k && empfaenger(r))))
}

/// Opens that question.
pub(crate) async fn ask_recipient_owed_day(
    ctx: &mut Ctx,
    vorgang: Uuid,
    beleg: Uuid,
    f: &Felder,
    proposed: Option<IssuerAnswer>,
) -> Result<(), Error> {
    let mut c = recipient_owed_day_choices(f.belegdatum.as_ref().map(|d| d.wert));
    // A month without its year: its last day is the proposal of the section (Nummer 3a).
    if let Some((_, to)) = crate::supply_date::open_month(f) {
        for x in c.iter_mut().filter(|x| x.code == "section") {
            x.inputs[0].proposal = Some(to.to_string());
        }
    }
    let codes: Vec<&str> = c.iter().map(|x| x.code.as_str()).collect();
    let mut bezug = choices_bezug(&c, None, None);
    bezug["frage_en"] = json!("No time of the supply was found on the pages. When was the service performed?");
    bezug["frage_de"] =
        json!("Auf den Seiten wurde kein Leistungszeitpunkt gefunden. Wann wurde die Leistung erbracht?");
    bezug["beleg_id"] = json!(beleg);
    bezug["question_kind"] = json!(QuestionKind::MissingSupplyDate);
    bezug[RECIPIENT_OWED] = json!(true);
    bezug["proposed"] = json!(proposed.map(IssuerAnswer::code));
    crate::eingang::rueckfrage_anlegen(ctx, vorgang, QUESTION, &codes, bezug).await?;
    Ok(())
}

/// The question for the day of the supply, as a reading asks it.
pub(crate) fn missing_day() -> ReadingQuestion {
    ReadingQuestion {
        kind: QuestionKind::MissingSupplyDate,
        field: None,
        free_text: false,
        options: vec![],
        proposed: None,
        flags: vec![],
    }
}

/// Asks for the day of the supply of the case's Beleg when its data name none and Vorsteuer can
/// arise from it, or the recipient may owe its tax; true when it asked.
pub(crate) async fn ask_missing_day(ctx: &mut Ctx, vorgang: Uuid) -> Result<bool, Error> {
    let beleg: Option<Uuid> =
        sqlx::query_scalar("select id from beleg where vorgang_id = $1 and eigenbeleg is null order by nummer limit 1")
            .bind(vorgang)
            .fetch_optional(ctx.db())
            .await?;
    let Some(beleg) = beleg else { return Ok(false) };
    let Some(f) = crate::eingang::verlauf(ctx, beleg)
        .await?
        .into_iter()
        .next()
        .map(|d| d.felder)
    else {
        return Ok(false);
    };
    let tag = crate::rechnungspruefung::pruef_tag(&f, ctx.heute());
    let ku = crate::regeln::status(ctx, tag).await.is_ok_and(|s| s.kleinunternehmer);
    if f.leistungsdatum.is_some()
        || f.belegdatum.is_none()
        || crate::rechnungsbesitz::supply_confirmed(ctx, beleg).await?.is_some()
    {
        return Ok(false);
    }
    if crate::supply_date::vorsteuer_possible(&f, ku) {
        crate::eingang::set_held(ctx, vorgang, &[QUESTION.into()]).await?;
        open_question(ctx, vorgang, beleg, &missing_day(), &f).await?;
    } else if f.prepaid_credit.is_none() && recipient_may_owe(ctx, &f).await? {
        crate::eingang::set_held(ctx, vorgang, &[QUESTION.into()]).await?;
        ask_recipient_owed_day(ctx, vorgang, beleg, &f, None).await?;
    } else {
        return Ok(false);
    }
    Ok(true)
}

/// Opens the Rückfrage "Ist das ein Beleg?" after the reading found none.
pub(crate) async fn open_not_a_beleg(ctx: &mut Ctx, vorgang: Uuid, k: NotABelegKind) -> Result<Uuid, Error> {
    let (en, de) = match k {
        NotABelegKind::PrivatePhoto => ("a private photo", "ein privates Foto"),
        NotABelegKind::Advertising => ("advertising", "Werbung"),
        NotABelegKind::EmptyPage => ("an empty page", "eine leere Seite"),
        NotABelegKind::Other => ("no business document", "kein Geschäftsdokument"),
        NotABelegKind::AuthorityLetter => ("a letter of an authority", "ein Schreiben einer Behörde"),
        NotABelegKind::DeliveryNote => ("a delivery note", "ein Lieferschein"),
        NotABelegKind::OrderConfirmation => ("an order confirmation", "eine Auftragsbestätigung"),
        NotABelegKind::Contract => ("a contract", "ein Vertrag"),
    };
    let c = not_a_beleg_choices();
    let codes: Vec<&str> = c.iter().map(|x| x.code.as_str()).collect();
    let mut bezug = choices_bezug(&c, None, None);
    bezug["frage_de"] = json!(format!(
        "Das sieht nicht nach einem Beleg aus ({de}). Was soll damit geschehen?"
    ));
    bezug["frage_en"] = json!(format!(
        "This does not look like a Beleg ({en}). What should happen with it?"
    ));
    bezug["reason"] = json!(k);
    crate::eingang::rueckfrage_anlegen(ctx, vorgang, NOT_A_BELEG, &codes, bezug).await
}

/// Answers a reading question: the answer (an option key, or the typed text) is written to its
/// field as a record of the person, the checks run again, and the case continues as after a
/// reading (Vorschlag, state, `case.ready`).
pub(crate) async fn answer(
    ctx: &mut Ctx,
    rueckfrage: Uuid,
    vorgang: Uuid,
    antwort: &str,
    inputs: &std::collections::BTreeMap<String, String>,
) -> Result<(), Error> {
    let bezug: Value = sqlx::query_scalar("select coalesce(bezug, '{}'::jsonb) from rueckfrage where id = $1")
        .bind(rueckfrage)
        .fetch_one(ctx.db())
        .await?;
    let antworten: Vec<String> = sqlx::query_scalar("select antworten from rueckfrage where id = $1")
        .bind(rueckfrage)
        .fetch_one(ctx.db())
        .await
        .map(|v: Value| serde_json::from_value(v).unwrap_or_default())?;
    check_inputs(&bezug, antwort, inputs)?;
    let frei = bezug["free_text"].as_bool().unwrap_or(false);
    if antwort.trim().is_empty() || (!frei && !antworten.iter().any(|a| a == antwort)) {
        return Err(crate::validation(
            format!(
                "{antwort} is no answer to this Rückfrage; answers: {}",
                antworten.join(", ")
            ),
            format!(
                "{antwort} ist keine Antwort auf diese Rückfrage; Antworten: {}",
                antworten.join(", ")
            ),
        ));
    }
    // "Deduct anyway" rests on facts outside the defective invoice; the Unternehmer bears the
    // burden of proof (Abschnitt 15.2 Abs. 2 Satz 4 UStAE): a product rule asks for the reason
    // (kb hinweise-beim-lesen-eines-belegs.md, "Wer die Wahl trifft"; re-lesen-012).
    if bezug["invoice_defect"] == json!(true)
        && antwort == DEDUCT
        && ctx.begruendung().is_none_or(|b| b.trim().is_empty())
    {
        return Err(crate::validation(
            "deducting the Vorsteuer anyway needs the reason why the deduction holds",
            "Für „Vorsteuer trotzdem abziehen“ fehlt der Grund, warum der Abzug trotzdem zusteht.",
        )
        .next("Answer again with the reason as rationale (for example where the missing detail is documented).")
        .next_de("Antworte erneut und gib den Grund an (zum Beispiel, wo die fehlende Angabe belegt ist)."));
    }
    // A program's answer who changed the amount is kept (the log, and preselected for the person);
    // the hold stays until a person answers (kb "Wer die Wahl trifft"; re-lesen-015).
    if (bezug[HANDWRITTEN] == json!(true) || bezug[TIP_RECIPIENT] == json!(true)) && !by_person(ctx) {
        sqlx::query("update rueckfrage set bezug = bezug || $2 where id = $1")
            .bind(rueckfrage)
            .bind(json!({ "proposed": antwort }))
            .execute(ctx.db())
            .await?;
        ctx.warn(
            "hold_needs_person",
            "The answer is saved; the Beleg stays held until a person answers this question.",
            "Die Antwort ist gespeichert; der Beleg bleibt angehalten, bis eine Person diese Frage beantwortet hat.",
        );
        return Ok(());
    }
    // A date in doubt is what the Beleg says: a person looks and answers, a program never picks
    // the reading (kb belegfunktion-und-aufbewahrung.md, "Datum, dessen Lesart der Beleg nicht
    // festlegt", Nummer 5 and 7).
    if bezug.get(DATE_READINGS).is_some() && !by_person(ctx) {
        return Err(Error::new(
            decuma_commands::Code::NeedsHuman,
            "a person answers the question on a date in doubt",
        )
        .de("Die Frage nach einem zweifelhaften Datum beantwortet ein Mensch mit Blick auf den Beleg.")
        .next("Ask a person of the Mandant to look at the Beleg and answer it.")
        .next_de("Bitte eine Person, auf den Beleg zu schauen und sie zu beantworten."));
    }
    if bezug[RECORD_ONLY] == json!(true) {
        if !by_person(ctx) {
            return Err(
                Error::new(decuma_commands::Code::NeedsHuman, "a person answers this question")
                    .de("Diese Frage beantwortet ein Mensch.")
                    .next("Ask a person of the Mandant to answer it.")
                    .next_de("Bitte eine Person, sie zu beantworten."),
            );
        }
        sqlx::query("update rueckfrage set zustand = 'beantwortet', antwort = $2, beantwortet_am = $3 where id = $1")
            .bind(rueckfrage)
            .bind(antwort)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        // A case that was only this question ends with it.
        let rest: bool = sqlx::query_scalar(
            "select exists(select 1 from beleg where vorgang_id = $1) or exists(select 1 from buchung where vorgang_id = $1)
                 or exists(select 1 from rueckfrage where vorgang_id = $1 and zustand <> 'beantwortet')",
        )
        .bind(vorgang)
        .fetch_one(ctx.db())
        .await?;
        if !rest {
            crate::eingang::erledigen(ctx, vorgang, "sonstiges", Some(antwort)).await?;
        }
        return Ok(());
    }
    let beleg: Uuid = bezug["beleg_id"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| crate::internal("reading question without beleg_id"))?;
    let alt = crate::eingang::verlauf(ctx, beleg)
        .await?
        .into_iter()
        .next()
        .map(|d| d.felder)
        .unwrap_or_default();
    let mut felder = match bezug["field"].as_str() {
        Some(field) => set_field(&alt, field, antwort.trim())?,
        None => alt,
    };
    let date_answer = bezug.get(DATE_READINGS).is_some();
    if date_answer && bezug["field"] == "belegdatum" {
        follow_invoice_date(&mut felder);
    }
    if bezug[TIP_RECIPIENT] == json!(true) && antwort == CORRECTED_DOCUMENT {
        let corrected: Option<Uuid> = inputs.get(CORRECTED_BELEG).and_then(|i| i.trim().parse().ok());
        let there: bool =
            sqlx::query_scalar("select exists(select 1 from beleg where id = $1 and id <> $2 and eigenbeleg is null)")
                .bind(corrected)
                .bind(beleg)
                .fetch_one(ctx.db())
                .await?;
        if !there {
            return Err(crate::validation(
                "the corrected bill is another Beleg of this Mandant",
                "Die berichtigte Rechnung ist ein anderer Beleg dieses Mandanten.",
            )
            .next("File the corrected bill as a Beleg and give its id.")
            .next_de("Lege die berichtigte Rechnung als Beleg ab und gib ihn an."));
        }
        if let Some(d) = inputs.get(CORRECTED_RECEIVED).and_then(|d| d.trim().parse().ok()) {
            not_in_the_future(ctx, d)?;
        }
        if let Some(c) = corrected {
            crate::eingang::close_own_case(ctx, c, vorgang, "Berichtigte Rechnung").await?;
        }
        sqlx::query("update rueckfrage set bezug = bezug || $2 where id = $1")
            .bind(rueckfrage)
            .bind(json!({ CORRECTED_BELEG: corrected, CORRECTED_RECEIVED: inputs.get(CORRECTED_RECEIVED).map(|d| d.trim()) }))
            .execute(ctx.db())
            .await?;
    }
    for (field, value) in inputs
        .iter()
        .filter(|(f, _)| ![CREDITED_ON, CORRECTED_BELEG, CORRECTED_RECEIVED].contains(&f.as_str()))
    {
        felder = set_field(&felder, field, value.trim())?;
        if field == "supply_period" {
            if crate::supply_date::month_end(value.trim()).is_none() {
                return Err(unfit(field)
                    .next("Give the month as YYYY-MM.")
                    .next_de("Gib den Monat mit Jahr an (JJJJ-MM)."));
            }
            crate::supply_date::from_reading(&mut felder, false);
        }
    }
    let issuer_answer = IssuerAnswer::of(antwort).filter(|_| bezug[RECIPIENT_OWED] == json!(true));
    let credited: Option<NaiveDate> = inputs.get(CREDITED_ON).and_then(|d| d.trim().parse().ok());
    if let (Some(a), Some(b)) = (issuer_answer, felder.belegdatum.clone())
        && a != IssuerAnswer::SuppliedInInvoiceMonth
    {
        felder.leistungsdatum = a.day(b.wert, credited).map(|wert| Feld {
            wert,
            zustand: Zustand::Gelesen,
        });
        felder.prepaid_credit = a.credit().then_some(Feld {
            wert: true,
            zustand: Zustand::Gelesen,
        });
    }
    sqlx::query("update rueckfrage set zustand = 'beantwortet', antwort = $2, beantwortet_am = $3 where id = $1")
        .bind(rueckfrage)
        .bind(antwort)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    // A person's answer holds for the issuer's later Belege; a program's for this Beleg only. The
    // invoice month and credit of the invoice's month are what a later Beleg can repeat.
    let repeats = match (felder.belegdatum.as_ref(), issuer_answer) {
        (_, Some(IssuerAnswer::PrepaidOther)) => true,
        (Some(b), Some(a)) => {
            let month = |d: NaiveDate| d.format("%Y-%m").to_string();
            let day = credited.or(felder.leistungsdatum.as_ref().map(|d| d.wert));
            a != IssuerAnswer::PrepaidOther && day.map(month) == Some(month(b.wert))
        }
        _ => false,
    };
    let facts = issuer_facts(ctx, &felder).await?;
    if repeats && by_person(ctx) && (facts.ust_idnr.is_some() || facts.name.is_some()) {
        sqlx::query("update rueckfrage set bezug = bezug || $2 where id = $1")
            .bind(rueckfrage)
            .bind(json!({ ISSUER: facts, "issuer_name": felder.aussteller.as_ref().map(|a| &a.wert) }))
            .execute(ctx.db())
            .await?;
    }
    let (mut gesperrt, mut kein_vorschlag) = apply(ctx, &mut felder).await?;
    // The day a person answered stands: the range check does not put it in doubt again.
    if date_answer && let Some(field) = bezug["field"].as_str() {
        let day = match field {
            "belegdatum" => felder.belegdatum.as_mut(),
            "leistungsdatum" => felder.leistungsdatum.as_mut(),
            _ => None,
        };
        if let Some(d) = day {
            d.zustand = Zustand::Gelesen;
        }
        // The range check holds on while it still doubts the other date.
        let doubtful = |x: &Option<Feld<NaiveDate>>| x.as_ref().is_some_and(|x| x.zustand == Zustand::BittePruefen);
        if !doubtful(&felder.belegdatum) && !doubtful(&felder.leistungsdatum) {
            gesperrt.retain(|h| h != FindingCode::DateOutOfRange.as_str());
        }
    }
    if issuer_answer == Some(IssuerAnswer::PrepaidOther) {
        kein_vorschlag = true;
        prepaid_other_hint(ctx);
    }
    // The next date in doubt (the day of the supply after the Belegdatum), on this record.
    let step = date_step(ctx, beleg, &mut felder, &gesperrt, kein_vorschlag, None).await?;
    let begruendung = [ctx.begruendung().map(str::to_owned), step.note]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let begruendung = (!begruendung.is_empty()).then(|| begruendung.join("; "));
    crate::eingang::belegdaten_schreiben(ctx, beleg, "person", &felder, begruendung.as_deref()).await?;
    let flags = stored_flags(ctx, beleg).await?;
    if let Some(a) = &step.ask {
        open_date_question(ctx, vorgang, beleg, a, &felder).await?;
    }
    crate::eingang::abschliessen(ctx, beleg, vorgang, &felder, gesperrt, kein_vorschlag, &flags).await?;
    if bezug[HANDWRITTEN] == json!(true)
        && let Some((code, _, _, en, de)) = HANDWRITTEN_ANSWERS.iter().find(|a| a.0 == antwort)
    {
        ctx.warn(code, en, de);
    }
    // The choice shapes the Vorschlag: waiting books without Vorsteuer until the corrected invoice
    // (incoming_invoice.receive_amendment); without Vorsteuer for good books the gross amount.
    if bezug["question_kind"] == json!(QuestionKind::MissingSupplyDate) || bezug["invoice_defect"] == json!(true) {
        match antwort {
            WAIT_FOR_AMENDMENT => {
                crate::eingang::vorschlag_aendern(ctx, vorgang, |e| e.auf_berichtigung_warten = true).await?
            }
            WITHOUT_VORSTEUER => crate::eingang::vorschlag_aendern(ctx, vorgang, without_vorsteuer).await?,
            _ => {}
        }
    }
    Ok(())
}

/// A net amount in doubt because the Beleg prints none per rate: read without doubt, the tax of its
/// rate and the total of the Beleg settle it when the tax fits the rate and all lines add up to the
/// total exactly (§ 14 Abs. 4 Satz 1 Nr. 7 and 8 UStG: net, rate and tax belong together). A rule of
/// the certainty of the reading, not of the tax: `apply` checks the result as any other. The gross
/// of such a line follows. One amount that does not fit, or is in doubt itself, leaves every doubt.
pub(crate) fn net_proved_by_the_printed_amounts(f: &mut Felder) {
    let read = |x: &Option<Feld<Betrag>>| x.as_ref().filter(|x| x.zustand == Zustand::Gelesen).map(|x| x.wert);
    let doubtful = |x: &Option<Feld<Betrag>>| x.as_ref().is_some_and(|x| x.zustand == Zustand::BittePruefen);
    if !f.zeilen.iter().any(|z| doubtful(&z.netto)) {
        return;
    }
    let Some(total) = read(&f.brutto) else { return };
    let mut sum = Betrag::ZERO;
    for z in &f.zeilen {
        let (Some(net), Some(rate), Some(tax)) =
            (z.netto.as_ref().map(|n| n.wert), read(&z.steuersatz), read(&z.steuer))
        else {
            return;
        };
        let proved = rate > Betrag::ZERO && crate::regeln::steuer_aus_netto(net, rate) == tax;
        if (doubtful(&z.netto) && !proved) || z.brutto.as_ref().is_some_and(|b| b.wert != net + tax) {
            return;
        }
        sum += net + tax;
    }
    if sum != total {
        return;
    }
    for z in &mut f.zeilen {
        for x in [&mut z.netto, &mut z.brutto].into_iter().flatten() {
            x.zustand = Zustand::Gelesen;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_reader_mark_on_a_day_read_one_way_asks_nothing() {
        use super::{Doubt, doubt_of};
        let d = |m, t| chrono::NaiveDate::from_ymd_opt(2026, m, t).unwrap();
        // Nummer 1: day over 12 reads one way; Nummer 7: after the day the Beleg came in.
        assert_eq!(doubt_of(d(11, 13), true, false, Some(d(12, 3))), Doubt::No);
        assert_eq!(doubt_of(d(11, 3), true, false, Some(d(12, 3))), Doubt::Order);
        assert_eq!(doubt_of(d(12, 13), true, false, Some(d(12, 3))), Doubt::Other);
    }

    /// Without tax from the Beleg, two readings in one calendar year but in two Wirtschaftsjahre
    /// (beginning in April) give different results: asked (kb belegfunktion-und-aufbewahrung.md,
    /// "Datum, dessen Lesart der Beleg nicht festlegt", Nummer 3: the Geschäftsjahr is a result).
    #[test]
    fn readings_in_two_wirtschaftsjahre_are_asked() {
        use super::{DateDoubt, DateFacts, Doubt, date_doubt};
        let d = |s: &str| s.parse::<chrono::NaiveDate>().unwrap();
        let x = |wj_monat| DateFacts {
            received: Some(d("2026-05-01")),
            recipient_owes: false,
            vorsteuer: false,
            vaz: "monat".into(),
            foreign: false,
            own_tax: false,
            wj_monat,
        };
        let asked = |wj| matches!(date_doubt((d("2026-03-04"), Doubt::Order), None, &x(wj)), Some((_, DateDoubt::Ask(r))) if r.len() == 2);
        assert!(!asked(1) && asked(4));
    }

    #[test]
    fn a_handwritten_amount_gates_and_a_handwritten_note_does_not() {
        let o = |field: &str| -> super::ReadingOutcome {
            serde_json::from_value(serde_json::json!({ "outcome": "flagged",
                "flags": [{ "code": "handwritten_addition", "field": field }] }))
            .unwrap()
        };
        let gates = |field| super::flags_of(&o(field)).into_iter().any(super::flag_gates);
        assert!(gates("zeilen[0].brutto") && gates("brutto") && gates("zeilen.1.steuersatz"));
        assert!(!gates("leistung"));
    }

    use super::*;
    use crate::eingang::ZeileFelder;

    /// Net and rate only: the tax the issuer shows or owes is part of the expense.
    #[test]
    fn without_vorsteuer_the_tax_of_a_net_line_is_expense() {
        let mut z = crate::erfassung::ZeileErfassung {
            netto: Some(b("240.00")),
            steuersatz: Some(b("19")),
            ..Default::default()
        };
        super::line_without_vorsteuer(&mut z);
        assert_eq!((z.brutto, z.netto, z.steuersatz), (Some(b("285.60")), None, None));
    }

    fn b(s: &str) -> Betrag {
        s.parse().unwrap()
    }
    fn feld<T>(wert: T) -> Option<Feld<T>> {
        Some(Feld {
            wert,
            zustand: Zustand::Gelesen,
        })
    }

    /// A net amount the Beleg does not print per rate, next to a printed tax, rate and total: the
    /// doubt ends when all of them fit, and stays when one does not or is itself in doubt.
    #[test]
    fn a_doubtful_net_is_settled_by_the_printed_amounts_around_it() {
        let doubt = |wert: &str| {
            Some(Feld {
                wert: b(wert),
                zustand: Zustand::BittePruefen,
            })
        };
        let line = |n: &str, r: &str, t: &str| ZeileFelder {
            netto: doubt(n),
            steuersatz: feld(b(r)),
            steuer: feld(b(t)),
            ..Default::default()
        };
        let beleg = || Felder {
            brutto: feld(b("424.05")),
            zeilen: vec![line("297.00", "19", "56.43"), line("66.00", "7", "4.62")],
            ..Default::default()
        };
        let settled = |mut f: Felder| {
            net_proved_by_the_printed_amounts(&mut f);
            !f.zu_pruefen()
        };
        assert!(settled(beleg()));
        // The gross of the line, added up from the net, with it.
        let mut f = beleg();
        f.zeilen[0].brutto = doubt("353.43");
        assert!(settled(f));
        let altered: [fn(&mut Felder); 8] = [
            // Another total: the sum does not close.
            |f| f.brutto.as_mut().unwrap().wert = "424.06".parse().unwrap(),
            // The total itself is in doubt, or not read.
            |f| f.brutto.as_mut().unwrap().zustand = Zustand::BittePruefen,
            |f| f.brutto = None,
            // The tax is in doubt, or does not fit the rate although the sum closes.
            |f| f.zeilen[0].steuer.as_mut().unwrap().zustand = Zustand::BittePruefen,
            |f| {
                f.zeilen[0].netto.as_mut().unwrap().wert = "296.00".parse().unwrap();
                f.zeilen[1].netto.as_mut().unwrap().wert = "67.00".parse().unwrap();
            },
            // The rate is in doubt; a line of rate 0, whose tax proves nothing.
            |f| f.zeilen[0].steuersatz.as_mut().unwrap().zustand = Zustand::BittePruefen,
            |f| {
                let z = &mut f.zeilen[1];
                z.steuersatz.as_mut().unwrap().wert = Betrag::ZERO;
                z.steuer.as_mut().unwrap().wert = Betrag::ZERO;
                z.netto.as_mut().unwrap().wert = "70.62".parse().unwrap();
            },
            // A printed gross of the line that differs.
            |f| {
                f.zeilen[0].brutto = Some(Feld {
                    wert: "353.40".parse().unwrap(),
                    zustand: Zustand::Gelesen,
                })
            },
        ];
        for (n, change) in altered.iter().enumerate() {
            let mut f = beleg();
            change(&mut f);
            assert!(!settled(f), "{n}");
        }
    }

    #[test]
    fn set_field_writes_a_line_and_mark_names_it() {
        let f = Felder {
            zeilen: vec![ZeileFelder {
                netto: feld(b("10")),
                ..Default::default()
            }],
            ..Default::default()
        };
        let g = set_field(&f, "zeilen[0].kategorie", "buerobedarf").unwrap();
        assert_eq!(g.zeilen[0].kategorie.as_ref().unwrap().wert, "buerobedarf");
        let g = set_field(&g, "leistungsdatum", "2026-03-01").unwrap();
        assert_eq!(g.leistungsdatum.as_ref().unwrap().wert.to_string(), "2026-03-01");
        assert!(set_field(&g, "brutto", "viel").is_err());
        let mut g = g;
        mark(
            &mut g,
            &[Finding {
                code: FindingCode::SumMismatch,
                fields: vec!["zeilen.0.netto".into()],
            }],
        );
        assert_eq!(g.zeilen[0].netto.as_ref().unwrap().zustand, Zustand::BittePruefen);
    }
}
