//! A Kategorie for a read Beleg that has none, and for a debit without Beleg (ADR 0045, #39): the
//! decision port is asked with the closed set of Kategorien the Mandant can book it under. A
//! confident answer becomes a Vorschlag with its reason; anything else a Rückfrage. Nothing is
//! booked, and no default is ever taken. A Regel that acted is served first by the consumer that
//! issues these Commands.

use std::sync::Arc;

use decuma_commands::{Actor, Code, Command, Ctx, Error, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_ports::{Entscheid, Entscheidung, Frage};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::category_offer::{self as offer, Basis};
use crate::eingang::{self, Feld, Herkunft, Zustand};
use crate::regeln::{self, KategorieRegel, SchluesselRegel, satz_text};
use crate::{internal, journal, not_found, validation};

/// The question as a provider sees it; the options are the keys of the closed set.
pub const FRAGE: &str = "Which Kategorie fits this Beleg?";
/// The question for a debit without Beleg.
pub const FRAGE_BANK: &str = "Which Kategorie fits this payment without a Beleg?";

/// The reason codes a decision may name: which fact of the question its answer rests on (the
/// other party, the text, the amount). A closed set like the options; the reason a person reads
/// is written from them in the reader's language, never from a provider's text.
pub const GRUENDE: [&str; 3] = ["gegenpartei", "text", "betrag"];

/// The reason of a Vorschlag a person chose from the Rückfrage.
pub const GRUND_GEWAEHLT: &str = "von dir gewählt";

/// What a proposal is about: its reason names the facts of a Beleg or of a Bankumsatz.
#[derive(Clone, Copy)]
pub enum Gegenstand {
    Beleg,
    Bankumsatz,
}

/// The reason of a proposal of the decision port in the reader's language, from its reason codes
/// (unknown codes are left out). Neutral: it says what the proposal rests on, not that it is right.
pub fn grund_text(g: Gegenstand, codes: &[String], s: Sprache) -> String {
    let wort = |c: &str| -> Option<&'static str> {
        Some(match (g, c) {
            (Gegenstand::Beleg, "gegenpartei") => s.pick("the issuer", "Aussteller"),
            (Gegenstand::Bankumsatz, "gegenpartei") => s.pick("the payee", "Empfänger"),
            (Gegenstand::Beleg, "text") => s.pick("the description of the service", "Text der Leistung"),
            (Gegenstand::Bankumsatz, "text") => s.pick("the payment reference", "Verwendungszweck"),
            (_, "betrag") => s.pick("the amount", "Betrag"),
            _ => return None,
        })
    };
    let w: Vec<&str> = codes.iter().filter_map(|c| wort(c)).collect();
    let Some((letztes, vorn)) = w.split_last() else {
        return match g {
            Gegenstand::Beleg => s.pick(
                "proposed from the details of the Beleg",
                "vorgeschlagen anhand der Angaben des Belegs",
            ),
            Gegenstand::Bankumsatz => s.pick(
                "proposed from the details of the Bankumsatz",
                "vorgeschlagen anhand der Angaben des Bankumsatzes",
            ),
        }
        .into();
    };
    let liste = if vorn.is_empty() {
        letztes.to_string()
    } else {
        format!("{}{}{letztes}", vorn.join(", "), s.pick(" and ", " und "))
    };
    format!("{} {liste}", s.pick("proposed from", "vorgeschlagen anhand von"))
}

/// The reason of a proposed answer of a Rückfrage in the reader's language: what it rests on and,
/// for beleg_folgt, that the Kategorie needs the Rechnung.
pub fn antwort_grund(
    g: Gegenstand,
    antwort: &str,
    kategorie_text: Option<&str>,
    codes: &[String],
    s: Sprache,
) -> String {
    let grund = grund_text(g, codes, s);
    match (antwort, kategorie_text) {
        ("beleg_folgt", Some(k)) => match s {
            Sprache::De => format!("{grund}; für „{k}“ braucht es die Rechnung"),
            Sprache::En => format!("{grund}; \"{k}\" needs the invoice"),
        },
        _ => grund,
    }
}

/// Whether the decision port may propose a Kategorie booked with this Steuerschlüssel: an expense
/// that needs no further fact from the person (`nachfrage`, Bewirtung) with an ordinary input
/// treatment (no tax owed by the recipient, no Zusammenfassende Meldung: such a treatment is a
/// decision of the person, never of a model). `ohne_beleg`: the key is also allowed on an
/// Eigenbeleg (kb buchfuehrung/eigenbeleg.md, "Folgen für die Software": an Eigenbeleg over an
/// input service takes only a key without Vorsteuer or a § 13b key; § 15 Abs. 1 Satz 1 Nr. 1
/// Satz 2 UStG). A key without a rate that an Eigenbeleg cannot carry rests on a document of its
/// own (Einfuhrumsatzsteuer: the customs notice; a tax-free intra-Community acquisition): never
/// proposed either. `satz_gelesen`: the key follows the rate read on the Beleg's line; a positive
/// rate read there answers a `nachfrage` about the tax the Beleg shows, as a steuersatz given to the
/// capture does (a rate of 0 does not: it cannot tell a tax-free supply from tax not shown).
pub fn vorschlagbar(k: &KategorieRegel, r: &SchluesselRegel, ohne_beleg: bool, satz_gelesen: bool) -> bool {
    k.richtung == "ausgabe"
        && (k.nachfrage.is_none() || (satz_gelesen && r.satz.is_some_and(|s| s > Betrag::ZERO)))
        && k.schluessel != "bewirtung"
        && r.richtung == "eingang"
        && r.steuer_schuldet.as_deref() != Some("empfaenger")
        && !r.zusammenfassende_meldung
        && (r.satz.is_some() || r.eigenbeleg_zulaessig)
        && (!ohne_beleg || r.eigenbeleg_zulaessig)
}

/// The Kategorien the port may propose on the day: `schluessel` names the Steuerschlüssel a
/// Kategorie would be booked with (one of them must pass `vorschlagbar`, be valid for the Mandant
/// that day, and have its Konto in the Kontenplan).
/// `passt` decides which pairs of Kategorie and Steuerschlüssel are in the set (`vorschlagbar` for
/// the decision port). `ku_brutto`: a Kleinunternehmer's input key with Vorsteuer passes too, the
/// Vorschlag of a Beleg books it without Vorsteuer (eingang::ohne_vorsteuer_fuer_ku).
async fn menge(
    ctx: &mut Ctx,
    betrieb: Uuid,
    datum: chrono::NaiveDate,
    schluessel: impl Fn(&KategorieRegel) -> Vec<&String>,
    passt: impl Fn(&KategorieRegel, &SchluesselRegel) -> bool,
    ku_brutto: bool,
) -> Result<Vec<KategorieRegel>, Error> {
    let (_, kategorien) = regeln::kategorien(ctx, datum).await?;
    let plan = journal::plan(ctx, betrieb, datum, false).await?;
    let status = regeln::status(ctx, datum).await?;
    let ku_ohne_vorsteuer =
        |r: &SchluesselRegel| ku_brutto && status.kleinunternehmer && r.richtung == "eingang" && r.vorsteuer();
    Ok(kategorien
        .into_iter()
        .filter(|k| {
            schluessel(k).into_iter().any(|key| {
                plan.regel(key).is_ok_and(|r| {
                    passt(k, r) && (ku_ohne_vorsteuer(r) || journal::zulassen(r, status, &plan.schluessel).is_ok())
                }) && plan.konto_der_regel(k.konto_fuer(key)).is_ok()
            })
        })
        .collect())
}

/// The issuer's USt-IdNr. has the valid format of another member state (rule data `ustid/format`;
/// DE and XI are not abroad for this question).
pub(crate) async fn eu_issuer(ctx: &mut Ctx, f: &eingang::Felder) -> Result<bool, Error> {
    let Some(n) = f.issuer_ust_idnr.as_ref() else {
        return Ok(false);
    };
    let n = crate::partner::normalisieren(&n.wert);
    let formate = crate::partner::ustid_formate(ctx).await?;
    Ok(crate::partner::format_gueltig(&n, &formate) && !n.starts_with("DE") && !n.starts_with("XI"))
}

/// The answers of the question on who owes the tax that are no Kategorie, as (code, German, English),
/// from the first question of kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Rückfragen bei
/// einer Rechnung aus dem Ausland" (the Kategorien cover the other services under § 13b Abs. 1 UStG
/// and the Erwerb).
pub const STEUERSCHULD_ANTWORTEN: [(&str, &str, &str); 4] = [
    (
        WERKLIEFERUNG,
        "Aussteller im Ausland oder in Nordirland, Werklieferung in Deutschland (Einbau oder Bearbeitung mit eigenem Material des Ausstellers)",
        "Issuer abroad or in Northern Ireland, Werklieferung in Germany (installation or processing with the issuer's own material)",
    ),
    (
        DOMESTIC_WAREHOUSE,
        "Ware aus einem Lager in Deutschland, mit deutscher Steuer berechnet",
        "Goods shipped from a warehouse in Germany, charged with German tax",
    ),
    (
        DOMESTIC_ESTABLISHMENT,
        "Rechnung einer beteiligten Betriebsstätte des Ausstellers in Deutschland (deutsche USt-IdNr. auf der Rechnung)",
        "Invoice of an establishment of the issuer in Germany that takes part (German USt-IdNr. on the invoice)",
    ),
    (NONE_OF_THESE, "Nichts davon", "None of these"),
];
/// § 13b Abs. 2 Nr. 1 UStG, also from an issuer in another member state: Kennzahl 84 and 85.
pub const WERKLIEFERUNG: &str = "werklieferung";
/// A delivery from a warehouse at home (§ 3 Abs. 6 Satz 1 UStG): the issuer owes the tax, Kennzahl 66.
pub const DOMESTIC_WAREHOUSE: &str = "domestic_warehouse";
/// An establishment at home that takes part (§ 13b Abs. 7 UStG): no § 13b, Kennzahl 66.
pub const DOMESTIC_ESTABLISHMENT: &str = "domestic_establishment";
/// None of the answers: the case keeps waiting for the person.
pub const NONE_OF_THESE: &str = "none_of_these";

/// The warnings of the answers that make no Vorschlag.
/// The place decides first (§ 3 Abs. 7 UStG, Abschnitt 3.12 Abs. 4 UStAE; kb reverse-charge-
/// eingangsleistungen.md, "Rückfragen bei einer Rechnung aus dem Ausland", Werklieferung, Ort):
/// installed on site in Germany is a Werklieferung here; a machine finished abroad and only
/// reassembled after the transport is delivered where the transport began (catalog
/// ustva-rc-werklieferung-001, -002).
pub const WERKLIEFERUNG_NEXT: (&str, &str) = (
    "First check where the supply took place: did the issuer install, build or found it on site in Germany, or assemble a machine from parts only here? Then it is a Werklieferung in Germany and you owe the tax as the recipient (§ 13b Abs. 2 Nr. 1 UStG, Kennzahl 84 and 85); the German tax shown is no Vorsteuer: capture the invoice with your Kategorie (expense or asset) and the Steuerschlüssel RC_AUSLAND_19 or RC_AUSLAND_7 on the net amount. Did he only reassemble a machine finished at his place after the transport? Then it is delivered where the transport began: from another member state an Erwerb (Kategorie wareneinkauf_eu), from a third country an import.",
    "Kläre zuerst, wo die Leistung ausgeführt wurde: Hat der Aussteller am Ort in Deutschland eingebaut, errichtet oder fundamentiert, oder eine Maschine erst hier aus Teilen betriebsfertig zusammengesetzt? Dann ist es eine Werklieferung in Deutschland, und du schuldest als Leistungsempfänger die Steuer (§ 13b Abs. 2 Nr. 1 UStG, Kennzahl 84 und 85); die ausgewiesene deutsche Steuer ist keine Vorsteuer: Erfasse die Rechnung mit deiner Kategorie (Aufwand oder Anschaffung) und dem Steuerschlüssel für die Leistung eines im Ausland ansässigen Unternehmers auf den Nettobetrag. Hat er nur eine bei ihm betriebsfertig hergestellte Maschine nach dem Transport wieder zusammengesetzt? Dann ist sie dort geliefert, wo der Transport begann: aus einem anderen Mitgliedstaat ein innergemeinschaftlicher Erwerb, aus dem Drittland eine Einfuhr.",
);
pub const NONE_OF_THESE_NEXT: (&str, &str) = (
    "Decuma does not book this invoice by itself: the German tax shown is no Vorsteuer while it is not clear who owes the tax. Ask the issuer what he supplied and from where, then capture the invoice with the treatment that applies.",
    "Decuma bucht diese Rechnung nicht von sich aus: Die ausgewiesene deutsche Steuer ist keine Vorsteuer, solange nicht feststeht, wer die Steuer schuldet. Kläre mit dem Aussteller, was er geliefert hat und von wo, und erfasse die Rechnung dann mit der passenden Behandlung.",
);

/// The answers of a domestic issuer to the question on who owes the tax (kb umsatzsteuer/reverse-
/// charge-eingangsleistungen.md, "Ausgewiesene deutsche Steuer ohne erkennbare Grundlage: wer
/// schuldet sie", Regel 1: the second answer always, the third only for an issuer at home).
pub const INLAND_ANTWORTEN: [(&str, &str, &str); 3] = [
    (
        ISSUER_OWES,
        "Der Aussteller schuldet die ausgewiesene Steuer zu Recht (Unternehmer mit Regelbesteuerung)",
        "The issuer rightly owes the tax shown (a business under the standard VAT regime)",
    ),
    (
        ISSUER_MAY_NOT_SHOW_TAX,
        "Aussteller im Inland, der keine Steuer ausweisen durfte (Kleinunternehmer oder steuerfreie Leistung)",
        "Issuer in Germany who may not show tax (small business or a tax-free supply)",
    ),
    (NONE_OF_THESE, "Nichts davon", "None of these"),
];
/// The issuer at home owes the tax shown: Vorsteuer Kennzahl 66 (§ 15 Abs. 1 Satz 1 Nr. 1 UStG).
pub const ISSUER_OWES: &str = "issuer_owes";
/// The issuer at home may not show tax: he owes it under § 14c Abs. 1 UStG, the recipient deducts
/// nothing (Abschnitt 15.2 Abs. 1 Satz 2 UStAE): gross on VST_KEINE.
pub const ISSUER_MAY_NOT_SHOW_TAX: &str = "issuer_may_not_show_tax";
/// The answers by which the issuer owes the tax shown and it is Vorsteuer (Kennzahl 66).
pub const ISSUER_OWES_ANSWERS: [&str; 3] = [DOMESTIC_WAREHOUSE, DOMESTIC_ESTABLISHMENT, ISSUER_OWES];

pub const ISSUER_MAY_NOT_SHOW_TAX_NEXT: (&str, &str) = (
    "The issuer owes the tax shown, it is no Vorsteuer: the gross amount is booked as expense without Vorsteuer. Ask the issuer for a corrected invoice without tax.",
    "Der Aussteller schuldet die ausgewiesene Steuer, sie ist keine Vorsteuer: Der Bruttobetrag wird ohne Vorsteuer als Aufwand gebucht. Fordere beim Aussteller eine berichtigte Rechnung ohne Steuer an.",
);

/// Goods from another member state or from Northern Ireland (§ 30 Abs. 1, 2 UStG, Abschnitt 1.10
/// Abs. 3 UStAE: for goods Northern Ireland counts as Gemeinschaftsgebiet): an Erwerb, Kennzahl
/// 89/93 and 61; while the invoice shows German tax nothing is booked (ustva-ig-erwerb-008, -009;
/// ustva-rc-steuerschuldner-004, -006).
pub const GOODS_ERWERB: &str = "goods_erwerb";
pub const GOODS_FROM_XI: (&str, &str, &str) = (
    GOODS_ERWERB,
    "Ware aus Nordirland (innergemeinschaftlicher Erwerb)",
    "Goods from Northern Ireland (innergemeinschaftlicher Erwerb)",
);
pub const GOODS_FROM_EU_OR_XI: (&str, &str, &str) = (
    GOODS_ERWERB,
    "Aussteller in einem anderen EU-Staat oder in Nordirland, Ware von dort (innergemeinschaftlicher Erwerb)",
    "Issuer in another EU member state or in Northern Ireland, goods from there (innergemeinschaftlicher Erwerb)",
);
pub const GOODS_ERWERB_NEXT: (&str, &str) = (
    "Goods from another member state or Northern Ireland are an innergemeinschaftlicher Erwerb: you owe the tax (Kennzahl 89 or 93 and 61), the German tax shown is no Vorsteuer. Decuma books it once the invoice shows no German tax: ask the supplier for a corrected invoice, then capture it with the Kategorie wareneinkauf_eu.",
    "Ware aus einem anderen EU-Staat oder aus Nordirland ist ein innergemeinschaftlicher Erwerb: Du schuldest die Steuer (Kennzahl 89 oder 93 und 61), die ausgewiesene deutsche Steuer ist keine Vorsteuer. Decuma bucht ihn, sobald die Rechnung keine deutsche Steuer mehr ausweist: Fordere beim Lieferer eine berichtigte Rechnung an und erfasse sie dann mit der Kategorie Wareneinkauf aus einem anderen EU-Staat.",
);

/// Whether a code answers the question on who owes the tax (no Kategorie).
pub fn steuerschuld_antwort(code: &str) -> bool {
    code == GOODS_ERWERB
        || STEUERSCHULD_ANTWORTEN
            .iter()
            .chain(&INLAND_ANTWORTEN)
            .any(|a| a.0 == code)
}

/// Where the issuer sits, as far as the Belegdaten tell (USt-IdNr., Steuernummer, currency).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seat {
    /// The USt-IdNr. of another member state.
    Eu,
    /// Another sign of abroad (a foreign identifier or currency, rechnungspruefung::ausland_moeglich).
    Abroad,
    /// A USt-IdNr. of Northern Ireland (XI): third country for services, Gemeinschaftsgebiet for
    /// goods (§ 30 UStG, Abschnitt 1.10 Abs. 2 Satz 2, Abs. 3 UStAE).
    NorthernIreland,
    /// A German USt-IdNr. or Steuernummer and no sign of abroad.
    Domestic,
    Unknown,
}

pub(crate) async fn issuer_seat(ctx: &mut Ctx, f: &eingang::Felder) -> Result<Seat, Error> {
    Ok(match seat_of_beleg(ctx, f).await?.0 {
        Seat::Unknown => kept_seat(ctx, f).await?.unwrap_or(Seat::Unknown),
        s => s,
    })
}

/// The seat the Belegdaten tell (USt-IdNr., printed state, Steuernummer, currency), without a kept one,
/// and whether it rests on the printed address.
async fn seat_of_beleg(ctx: &mut Ctx, f: &eingang::Felder) -> Result<(Seat, bool), Error> {
    let formats = crate::partner::ustid_formate(ctx).await?;
    Ok(offer::seat_of(f, &formats))
}

/// The seat that decides the Kategorien of a line without German tax, and what it rests on.
async fn seat_for_offer(ctx: &mut Ctx, f: &eingang::Felder) -> Result<(Seat, Basis), Error> {
    let formats = crate::partner::ustid_formate(ctx).await?;
    Ok(match offer::offer_seat(f, &formats) {
        // Signs that contradict each other are no reason to take an earlier answer.
        (Seat::Unknown, b) if offer::no_sign(f) => kept_seat(ctx, f)
            .await?
            .map_or((Seat::Unknown, b), |s| (s, Basis::Kept)),
        // The address alone, and a person said another seat before: every answer.
        (s, Basis::Address) if f.issuer_ust_idnr.is_none() && kept_seat(ctx, f).await?.is_some_and(|k| k != s) => {
            (Seat::Unknown, Basis::Unknown)
        }
        s => s,
    })
}

/// A line whose Kategorie waits for a person unless a number proposes it: no German tax, and an
/// issuer abroad, of unknown seat, or at home by an earlier answer alone (it preselects nothing).
fn asks_seat(seat: Seat, basis: Basis, z: &eingang::ZeileFelder) -> bool {
    offer::untaxed(z) && (seat != Seat::Domestic || basis != Basis::Number)
}

/// The seat a person chose for this issuer before (seat_remember).
async fn kept_seat(ctx: &mut Ctx, f: &eingang::Felder) -> Result<Option<Seat>, Error> {
    let Some(name) = f.aussteller.as_ref().map(|a| a.wert.clone()) else {
        return Ok(None);
    };
    let sitz: Option<String> = sqlx::query_scalar(
        "select sitz from geschaeftspartner where archiviert_am is null and lower(name) = lower($1) and seat_chosen order by erstellt_am limit 1",
    )
    .bind(name)
    .fetch_optional(ctx.db())
    .await?;
    Ok(match sitz.as_deref() {
        Some("inland") => Some(Seat::Domestic),
        Some("eu") => Some(Seat::Eu),
        Some("drittland") => Some(Seat::Abroad),
        _ => None,
    })
}

/// The answer that drops a kept seat (Regel 6: the question names it and lets the person change
/// it, since matching the issuer by name can err): every answer is offered again.
pub const SEAT_CHANGE: (&str, &str, &str) = (
    "seat_change",
    "Der angenommene Sitz stimmt nicht: alle Antworten zeigen",
    "The presumed seat is wrong: show every answer",
);

/// The sentence that names the presumed seat in the question, and what it rests on.
fn presumed_seat_text(seat: Seat, basis: Basis) -> (&'static str, &'static str) {
    match (basis, seat) {
        (Basis::Kept, Seat::Domestic) => (
            " Nach deiner Antwort zu einer früheren Rechnung geht Decuma davon aus, dass der Aussteller im Inland sitzt.",
            " From your answer on an earlier invoice Decuma presumes the issuer sits in Germany.",
        ),
        (Basis::Kept, Seat::Abroad | Seat::NorthernIreland) => (
            " Nach deiner Antwort zu einer früheren Rechnung geht Decuma davon aus, dass der Aussteller außerhalb der EU sitzt.",
            " From your answer on an earlier invoice Decuma presumes the issuer sits outside the EU.",
        ),
        (Basis::Kept, _) => (
            " Nach deiner Antwort zu einer früheren Rechnung geht Decuma davon aus, dass der Aussteller in einem anderen EU-Staat sitzt.",
            " From your answer on an earlier invoice Decuma presumes the issuer sits in another EU member state.",
        ),
        (_, Seat::Domestic) => (
            " Nach den Angaben auf der Rechnung geht Decuma davon aus, dass der Aussteller im Inland sitzt.",
            " From the details of the invoice Decuma presumes the issuer sits in Germany.",
        ),
        (_, Seat::Eu) => (
            " Nach den Angaben auf der Rechnung geht Decuma davon aus, dass der Aussteller in einem anderen EU-Staat sitzt.",
            " From the details of the invoice Decuma presumes the issuer sits in another EU member state.",
        ),
        _ => (
            " Nach den Angaben auf der Rechnung geht Decuma davon aus, dass der Aussteller außerhalb der EU sitzt.",
            " From the details of the invoice Decuma presumes the issuer sits outside the EU.",
        ),
    }
}

/// The answer SEAT_CHANGE of `question`: the kept seat of the issuer is dropped and the question
/// asked again with every answer, whatever the address prints.
pub(crate) async fn seat_forget(ctx: &mut Ctx, vorgang: Uuid, question: Uuid) -> Result<(), Error> {
    let beleg: Option<Uuid> = sqlx::query_scalar("select id from beleg where vorgang_id = $1 limit 1")
        .bind(vorgang)
        .fetch_optional(ctx.db())
        .await?;
    let Some(beleg) = beleg else { return Ok(()) };
    let Some(f) = eingang::verlauf(ctx, beleg).await?.into_iter().next().map(|d| d.felder) else {
        return Ok(());
    };
    if let Some(name) = f.aussteller.as_ref().map(|a| a.wert.trim().to_string()) {
        sqlx::query(
            "update geschaeftspartner set seat_chosen = false where archiviert_am is null and lower(name) = lower($1)",
        )
        .bind(name)
        .execute(ctx.db())
        .await?;
    }
    // The question of the lines without German tax, or the one on who owes the tax shown.
    let untaxed: bool = sqlx::query_scalar("select antworten ? $2 from rueckfrage where id = $1")
        .bind(question)
        .bind(OTHER_SUPPLY.0)
        .fetch_one(ctx.db())
        .await?;
    if untaxed {
        return ask_untaxed(ctx, vorgang, &f).await;
    }
    who_owes(ctx, vorgang, &f, (Seat::Unknown, Basis::Unknown)).await
}

/// Regel 6: the seat an answer to the question on who owes the tax presumes, kept on the issuer
/// (a Geschäftspartner of that name; a new supplier when there is none) for its later invoices,
/// when the Beleg told none (§ 13b Abs. 7 Satz 1, 2 UStG; ustva-rc-steuerschuldner-006). An answer
/// that presumes no seat keeps nothing.
pub(crate) async fn seat_remember(
    ctx: &mut Ctx,
    vorgang: Uuid,
    question: Uuid,
    antwort: &str,
    kategorien: &[String],
) -> Result<(), Error> {
    if !crate::reading::by_person(ctx) {
        return Ok(());
    }
    let beleg: Option<Uuid> = sqlx::query_scalar("select id from beleg where vorgang_id = $1 limit 1")
        .bind(vorgang)
        .fetch_optional(ctx.db())
        .await?;
    let Some(beleg) = beleg else { return Ok(()) };
    let Some(f) = eingang::verlauf(ctx, beleg).await?.into_iter().next().map(|d| d.felder) else {
        return Ok(());
    };
    let Some(name) = f
        .aussteller
        .as_ref()
        .map(|a| a.wert.trim().to_string())
        .filter(|n| !n.is_empty())
    else {
        return Ok(());
    };
    // Asked with every seat, also after the presumed one was called wrong: the answer is the seat.
    let every_seat: Option<bool> =
        sqlx::query_scalar("select (bezug->>'seat_unknown')::boolean from rueckfrage where id = $1")
            .bind(question)
            .fetch_one(ctx.db())
            .await?;
    if every_seat != Some(true) && issuer_seat(ctx, &f).await? != Seat::Unknown {
        return Ok(());
    }
    let Some(datum) = f.belegdatum.as_ref().map(|d| d.wert) else {
        return Ok(());
    };
    let (_, alle) = crate::regeln::kategorien(ctx, datum).await?;
    let key_of = |k: &str| {
        alle.iter()
            .find(|x| x.schluessel == k)
            .map(|x| x.steuerschluessel.values().cloned().collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let keys: Vec<String> = kategorien.iter().flat_map(|k| key_of(k)).collect();
    // Only what the answer decides (kb Regel 6; ustva-rc-steuerschuldner-007): "goods from another
    // member state or Northern Ireland" leaves Northern Ireland open, which decides Kennzahl 46/47
    // or 84/85 for a later service; "outside the EU or Northern Ireland" leaves Erwerb or Einfuhr
    // open for later goods. Neither keeps a seat.
    let sitz = match antwort {
        ISSUER_MAY_NOT_SHOW_TAX => Some("inland"),
        _ if keys.iter().any(|k| k.starts_with("RC_EU_")) => Some("eu"),
        _ => None,
    };
    let Some(sitz) = sitz else { return Ok(()) };
    let n = sqlx::query("update geschaeftspartner set sitz = $2, seat_chosen = true where archiviert_am is null and lower(name) = lower($1)")
        .bind(&name)
        .bind(sitz)
        .execute(ctx.db())
        .await?
        .rows_affected();
    if n == 0 {
        // ponytail: the country is not known, only the seat; land stays empty until the person sets it.
        sqlx::query(
            "insert into geschaeftspartner (mandant_id, id, rollen, name, land, sitz, erstellt_am, seat_chosen)
             values ($1, $2, array['lieferant'], $3, $4, $5, $6, true)",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(&name)
        .bind(if sitz == "inland" { "DE" } else { "" })
        .bind(sitz)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    }
    Ok(())
}

/// The answers offered by seat (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Ausgewiesene
/// deutsche Steuer ohne erkennbare Grundlage", Regeln 1, 5 and 6): abroad, the recipient-owed
/// Kategorien and `STEUERSCHULD_ANTWORTEN`, for Northern Ireland (XI) also goods from there; at
/// home, `INLAND_ANTWORTEN`; unknown, all of them, each seat-dependent one naming the seat it
/// presumes (none preselected, Regel 2).
pub fn answers_by_seat(seat: Seat) -> Vec<(&'static str, &'static str, &'static str)> {
    let mut a = match seat {
        Seat::Eu | Seat::Abroad | Seat::NorthernIreland => STEUERSCHULD_ANTWORTEN.to_vec(),
        Seat::Domestic => return INLAND_ANTWORTEN.to_vec(),
        Seat::Unknown => {
            let mut a: Vec<_> = STEUERSCHULD_ANTWORTEN
                .iter()
                .filter(|a| a.0 != NONE_OF_THESE)
                .copied()
                .collect();
            a.push(GOODS_FROM_EU_OR_XI);
            a.extend(INLAND_ANTWORTEN);
            return a;
        }
    };
    if seat == Seat::NorthernIreland {
        a.insert(0, GOODS_FROM_XI);
    }
    a
}

/// German tax shown without a basis the reading recognises (reading flag `tax_shown_without_basis`,
/// or the USt-IdNr. of another member state, `eu_issuer`): the tax shown is no Vorsteuer until the
/// person answered who owes it (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Ausgewiesene
/// deutsche Steuer ohne erkennbare Grundlage: wer schuldet sie": the question opens for every such
/// issuer, no answer preselected, no booking without an answer). An issuer abroad or of unknown
/// seat is asked per line for the Kategorie among those whose tax the recipient owes at the line's
/// rate (an issuer of another member state: § 13b Abs. 1 UStG and the Erwerb; else § 13b Abs. 2
/// Nr. 1 UStG; unknown: both), or one of the answers by seat; a Kategorie makes the Vorschlag,
/// whose booking takes the net amount while the tax shown is unpaid and refuses once it is paid
/// (journal::ausgewiesen_beim_empfaenger). An issuer at home, or a line without such a Kategorie:
/// one question on the Beleg with the answers by seat.
pub(crate) async fn steuerschuld_fragen(ctx: &mut Ctx, vorgang: Uuid, f: &eingang::Felder) -> Result<(), Error> {
    let kept = kept_seat(ctx, f).await?;
    let seat = match seat_of_beleg(ctx, f).await? {
        (Seat::Unknown, _) => kept.map_or((Seat::Unknown, Basis::Unknown), |s| (s, Basis::Kept)),
        (s, true) if kept.is_some_and(|k| k != s) => (Seat::Unknown, Basis::Unknown),
        (s, true) => (s, Basis::Address),
        (s, false) => (s, Basis::Number),
    };
    who_owes(ctx, vorgang, f, seat).await
}

/// That question for a seat and what it rests on: a kept one or the printed address can be called wrong.
async fn who_owes(
    ctx: &mut Ctx,
    vorgang: Uuid,
    f: &eingang::Felder,
    (seat, basis): (Seat, Basis),
) -> Result<(), Error> {
    let Some(datum) = f.belegdatum.as_ref().map(|d| d.wert) else {
        return Ok(());
    };
    let mut antworten = answers_by_seat(seat);
    let (zusatz_de, zusatz_en) = match basis {
        Basis::Kept | Basis::Address => {
            antworten.push(SEAT_CHANGE);
            presumed_seat_text(seat, basis)
        }
        _ => ("", ""),
    };
    let more = json!({ "seat_unknown": seat == Seat::Unknown });
    let betrieb: Uuid = sqlx::query_scalar("select betrieb_id from vorgang where id = $1")
        .bind(vorgang)
        .fetch_one(ctx.db())
        .await?;
    let mut offen = vec![];
    if seat != Seat::Domestic {
        for (i, z) in f.zeilen.iter().enumerate() {
            // An Erwerb with German tax shown has no rule (journal::ausgewiesen_beim_empfaenger): its
            // Kategorie is offered only for a line that shows no tax.
            let steuer = z.steuersatz.as_ref().is_some_and(|s| s.wert > Betrag::ZERO)
                || z.steuer.as_ref().is_some_and(|s| s.wert > Betrag::ZERO);
            let menge = menge(
                ctx,
                betrieb,
                datum,
                je_satz(z.steuersatz.as_ref().map(|s| s.wert)),
                |k, r| {
                    // Goods from Northern Ireland are an answer of their own (GOODS_FROM_XI).
                    let seat = if seat == Seat::NorthernIreland {
                        Seat::Abroad
                    } else {
                        seat
                    };
                    k.richtung == "ausgabe" && offer::key_by_seat(r, seat, !steuer)
                },
                false,
            )
            .await?;
            if menge.is_empty() {
                offen.clear();
                break;
            }
            offen.push((i, menge, None));
        }
    }
    if offen.is_empty() || f.zeilen.is_empty() {
        let mut texte_de = serde_json::Map::new();
        let mut texte_en = serde_json::Map::new();
        for (code, de, en) in &antworten {
            texte_de.insert(code.to_string(), json!(de));
            texte_en.insert(code.to_string(), json!(en));
        }
        let codes: Vec<&str> = antworten.iter().map(|a| a.0).collect();
        eingang::rueckfrage_anlegen(
            ctx,
            vorgang,
            "kategorie_waehlen",
            &codes,
            json!({
                "frage_de": format!("Diese Rechnung weist deutsche Steuer aus. Wer schuldet sie?{zusatz_de}"),
                "frage_en": format!("This invoice shows German tax. Who owes it?{zusatz_en}"),
                "seat_unknown": seat == Seat::Unknown,
                "antwort_texte": texte_de,
                "antwort_texte_de": texte_de,
                "antwort_texte_en": texte_en,
            }),
        )
        .await?;
        return Ok(());
    }
    let ids = rueckfragen_oeffnen(ctx, vorgang, f, offen, vec![], &antworten).await?;
    complete_question(ctx, &ids, (zusatz_de, zusatz_en), more).await
}

/// Adds the sentence on the presumed seat to questions, and facts to what they are about.
async fn complete_question(
    ctx: &mut Ctx,
    ids: &[Uuid],
    (de, en): (&str, &str),
    more: serde_json::Value,
) -> Result<(), Error> {
    sqlx::query(
        "update rueckfrage set bezug = jsonb_set(jsonb_set(bezug, '{frage_de}', to_jsonb(coalesce(bezug->>'frage_de', '') || $2)),
                               '{frage_en}', to_jsonb(coalesce(bezug->>'frage_en', '') || $3)) || $4 where id = any($1)",
    )
    .bind(ids)
    .bind(de)
    .bind(en)
    .bind(more)
    .execute(ctx.db())
    .await?;
    Ok(())
}

/// The answer of the question on who owes the tax of this Beleg's Vorgang, if given and no Kategorie.
pub(crate) async fn steuerschuld_answer(ctx: &mut Ctx, beleg: Uuid) -> Result<Option<String>, Error> {
    let codes: Vec<&str> = STEUERSCHULD_ANTWORTEN
        .iter()
        .chain(&INLAND_ANTWORTEN)
        .map(|a| a.0)
        .chain([GOODS_ERWERB])
        .collect();
    Ok(sqlx::query_scalar(
        "select r.antwort from beleg b join rueckfrage r on r.vorgang_id = b.vorgang_id
           where b.id = $1 and r.art = 'kategorie_waehlen' and r.zustand = 'beantwortet' and r.antwort = any($2)
           order by r.beantwortet_am desc limit 1",
    )
    .bind(beleg)
    .bind(&codes[..])
    .fetch_optional(ctx.db())
    .await?
    .flatten())
}

/// Whether the person answered the question on who owes the tax of this Beleg's Vorgang with an
/// answer by which the issuer owes the German tax shown (Kennzahl 66).
pub(crate) async fn issuer_owes_confirmed(ctx: &mut Ctx, beleg: Uuid) -> Result<bool, Error> {
    Ok(steuerschuld_answer(ctx, beleg)
        .await?
        .is_some_and(|a| ISSUER_OWES_ANSWERS.contains(&a.as_str())))
}

/// An answer of `STEUERSCHULD_ANTWORTEN`. The issuer owes the tax (a warehouse or an
/// establishment at home): the Vorschlag from the reading when every line has a Kategorie, its tax
/// as Vorsteuer (Kennzahl 66); else the person captures it. A Werklieferung or none of these: no
/// Vorschlag, the case waits for the person with the next step.
pub(crate) async fn steuerschuld_beantworten(ctx: &mut Ctx, vorgang: Uuid, antwort: &str) -> Result<(), Error> {
    // An establishment at home shows its German USt-IdNr. on the invoice (kb reverse-charge-
    // eingangsleistungen.md, table "Weist die Rechnung Steuer aus?"): without it in the
    // Belegdaten the answer is not taken.
    if antwort == DOMESTIC_ESTABLISHMENT && !deutsche_ust_idnr(ctx, vorgang).await? {
        return Err(validation(
            "an establishment in Germany shows its German USt-IdNr. on the invoice; the Belegdaten name none",
            "Eine Betriebsstätte in Deutschland nennt ihre deutsche USt-IdNr. auf der Rechnung; die Belegdaten nennen keine.",
        )
        .next("Enter the German USt-IdNr. the invoice shows as issuer_ust_idnr (beleg_data.correct), then answer again; if the invoice shows none, choose another answer.")
        .next_de("Trag die deutsche USt-IdNr. von der Rechnung als USt-IdNr. des Ausstellers ein und antworte dann erneut; nennt die Rechnung keine, wähle eine andere Antwort."));
    }
    if ISSUER_OWES_ANSWERS.contains(&antwort) && vorschlag_setzen(ctx, vorgang, &[]).await? {
        return Ok(());
    }
    if antwort == ISSUER_MAY_NOT_SHOW_TAX {
        // Regel 3: never Vorsteuer from this invoice; the gross amount is the expense.
        let (en, de) = ISSUER_MAY_NOT_SHOW_TAX_NEXT;
        ctx.warn(antwort, en, de);
        if vorschlag_ohne_vorsteuer(ctx, vorgang).await? {
            return Ok(());
        }
    }
    eingang::zustand_setzen(ctx, vorgang, "gelesen").await?;
    let next = match antwort {
        GOODS_ERWERB => Some(GOODS_ERWERB_NEXT),
        WERKLIEFERUNG => Some(WERKLIEFERUNG_NEXT),
        NONE_OF_THESE => Some(NONE_OF_THESE_NEXT),
        _ => None,
    };
    if let Some((en, de)) = next {
        ctx.warn(antwort, en, de);
    }
    Ok(())
}

/// The Vorschlag from the reading with every line booked without Vorsteuer (VST_KEINE, gross).
async fn vorschlag_ohne_vorsteuer(ctx: &mut Ctx, vorgang: Uuid) -> Result<bool, Error> {
    if !vorschlag_setzen(ctx, vorgang, &[]).await? {
        return Ok(false);
    }
    let v: Option<serde_json::Value> = sqlx::query_scalar("select vorschlag from vorgang where id = $1")
        .bind(vorgang)
        .fetch_one(ctx.db())
        .await?;
    let Some(mut v) = v.and_then(|v| serde_json::from_value::<eingang::Vorschlag>(v).ok()) else {
        return Ok(false);
    };
    crate::reading::without_vorsteuer(&mut v.erfassung);
    sqlx::query("update vorgang set vorschlag = $2 where id = $1")
        .bind(vorgang)
        .bind(crate::json(&v)?)
        .execute(ctx.db())
        .await?;
    Ok(true)
}

/// The issuer's USt-IdNr. in the last Belegdaten of the Vorgang is German (format of DE).
async fn deutsche_ust_idnr(ctx: &mut Ctx, vorgang: Uuid) -> Result<bool, Error> {
    let beleg: Option<Uuid> = sqlx::query_scalar("select id from beleg where vorgang_id = $1 order by nummer limit 1")
        .bind(vorgang)
        .fetch_optional(ctx.db())
        .await?;
    let Some(beleg) = beleg else {
        return Ok(false);
    };
    let Some(n) = eingang::verlauf(ctx, beleg)
        .await?
        .into_iter()
        .next()
        .and_then(|d| d.felder.issuer_ust_idnr)
        .map(|n| crate::partner::normalisieren(&n.wert))
    else {
        return Ok(false);
    };
    let formate = crate::partner::ustid_formate(ctx).await?;
    Ok(n.starts_with("DE") && crate::partner::format_gueltig(&n, &formate))
}

/// The Steuerschlüssel of a Kategorie for a line with this rate (none: the only one).
fn je_satz(satz: Option<Betrag>) -> impl Fn(&KategorieRegel) -> Vec<&String> {
    move |k| {
        match satz {
            Some(s) => k.steuerschluessel.get(&satz_text(Some(s))),
            None if k.steuerschluessel.len() == 1 => k.steuerschluessel.values().next(),
            None => None,
        }
        .into_iter()
        .collect()
    }
}

/// The system actor only: the installation asks the decision port, nobody else.
fn nur_installation(ctx: &Ctx) -> Result<(), Error> {
    if matches!(ctx.actor, Actor::System { .. }) {
        return Ok(());
    }
    Err(Error::new(
        Code::NotAllowed,
        "only the installation asks the decision port for a Kategorie",
    )
    .de("Das Entscheidungsmodul fragt nur die Installation selbst an."))
}

/// Asks the decision port outside the transaction (`Ctx::ask_all`), each question with what it is
/// about (ids that exist before this Command). A question somebody else asks, or no free turn: the
/// Command is refused and comes again, its caller delivers other Events meanwhile.
async fn entscheidungen_fragen(
    ctx: &mut Ctx,
    e: &Arc<Entscheidung>,
    fragen: Vec<(Frage, serde_json::Value)>,
) -> Result<Vec<(Entscheid, Option<decuma_ports::Verbrauch>)>, Error> {
    use decuma_commands::ask;
    let version = e.port.version();
    let mut all = vec![];
    for (frage, about) in &fragen {
        let (port, f) = (e.port.clone(), frage.clone());
        all.push(ask::Asking {
            question: ask::Question {
                kind: "decision",
                about: about.clone(),
                facts: json!({ "question": frage }),
                version: json!(version),
                busy: ask::Busy::Refuse,
            },
            out_of_time: json!("out of time"),
            port: Box::new(move || {
                Box::pin(async move {
                    let answer = match ask::in_time(port.entscheiden(&f)).await {
                        Some(Ok(a)) => Ok(json!(a)),
                        Some(Err(e)) => Err(json!(e)),
                        None => Err(json!("out of time")),
                    };
                    Ok(ask::Reply {
                        answer,
                        metering: port.metering(),
                    })
                })
            }),
        });
    }
    let answers = if version.is_some() {
        ctx.ask_all(all).await?
    } else {
        let mut v = vec![];
        for a in all {
            v.push((a.port)().await?.answer);
        }
        v
    };
    let kept =
        |v: serde_json::Value| serde_json::from_value::<decuma_ports::Antwort>(v).map_err(|e| json!(e.to_string()));
    Ok(fragen
        .iter()
        .zip(answers)
        .map(|((frage, _), a)| match a.and_then(kept) {
            Ok(a) => (decuma_ports::entscheid(frage, &a, e.schwelle), a.verbrauch),
            Err(g) => (
                Entscheid::Rueckfrage {
                    grund: g.as_str().unwrap_or_default().into(),
                    beste: None,
                },
                None,
            ),
        })
        .collect())
}

/// The usage a provider reported, as the Event `decision.usage` in this transaction (for
/// metering by an embedding product): `bezug` names the Beleg or the Bankumsatz.
fn verbrauch_melden(ctx: &mut Ctx, bezug: serde_json::Value, v: Option<decuma_ports::Verbrauch>) {
    if let Some(v) = v {
        let mut p = json!({ "einheiten": v.einheiten, "kosten": v.kosten, "modell": v.modell });
        if let (Some(p), Some(b)) = (p.as_object_mut(), bezug.as_object()) {
            p.extend(b.clone());
        }
        ctx.emit("decision.usage", p);
    }
}

/// What the Vorgang's one Beleg was read as, when it is a case for the question: lines of which
/// at least one has no Kategorie, a debit (an expense) amount, and the facts the question uses
/// (Aussteller, text, amounts per line) read without doubt; another field still to check does not
/// hold the decision back. `rueckfrage`: also while a Rückfrage `kategorie_waehlen` holds the Vorgang.
async fn lage(ctx: &mut Ctx, vorgang: Uuid, rueckfrage: bool) -> Result<Option<Lage>, Error> {
    let (zustand, vorschlag, betrieb): (String, bool, Uuid) =
        sqlx::query_as("select zustand, vorschlag is not null, betrieb_id from vorgang where id = $1")
            .bind(vorgang)
            .fetch_optional(ctx.db())
            .await?
            .ok_or_else(|| not_found("Vorgang", "Diesen Vorgang"))?;
    let belege: Vec<Uuid> = sqlx::query_scalar("select id from beleg where vorgang_id = $1 order by nummer")
        .bind(vorgang)
        .fetch_all(ctx.db())
        .await?;
    let [beleg] = belege.as_slice() else {
        return Ok(None);
    };
    if !(zustand == "gelesen" || (rueckfrage && zustand == "rueckfrage")) || vorschlag {
        return Ok(None);
    }
    let Some(daten) = eingang::verlauf(ctx, *beleg).await?.into_iter().next() else {
        return Ok(None);
    };
    let (record, f) = (daten.id, daten.felder);
    let fall = !fakten_unsicher(&f)
        && (rueckfrage || f.zeilen.iter().any(|z| z.kategorie.is_none()))
        && f.belegdatum.is_some()
        && f.brutto_gesamt().is_some_and(|b| b > Betrag::ZERO);
    Ok(fall.then_some(Lage {
        beleg: *beleg,
        betrieb,
        record,
        f,
    }))
}

/// A case for the question: its Beleg, its Betrieb, the record of its Belegdaten and their fields.
struct Lage {
    beleg: Uuid,
    betrieb: Uuid,
    record: Uuid,
    f: eingang::Felder,
}

/// A fact the question gives the provider is still "bitte prüfen": Aussteller, text, gross amount,
/// or an amount or rate of a line.
fn fakten_unsicher(f: &eingang::Felder) -> bool {
    let z = |x: Option<Zustand>| x == Some(Zustand::BittePruefen);
    z(f.aussteller.as_ref().map(|x| x.zustand))
        || z(f.leistung.as_ref().map(|x| x.zustand))
        || z(f.brutto.as_ref().map(|x| x.zustand))
        || f.zeilen.iter().any(|l| {
            [&l.netto, &l.steuersatz, &l.steuer, &l.brutto]
                .iter()
                .any(|x| z(x.as_ref().map(|x| x.zustand)))
        })
}

/// Sets the Vorschlag of a Vorgang from its reading with these Kategorien on the lines (index,
/// key, where it came from), and the state `vorgeschlagen` (`gelesen` while a field needs a look). False when the Vorgang is no case for
/// it any more.
pub(crate) async fn vorschlag_setzen(
    ctx: &mut Ctx,
    vorgang: Uuid,
    kategorien: &[(usize, String, Herkunft)],
) -> Result<bool, Error> {
    let Some(Lage {
        beleg, record, mut f, ..
    }) = lage(ctx, vorgang, true).await?
    else {
        return Ok(false);
    };
    let mut herkunft = vec![Herkunft::Gelesen; f.zeilen.len()];
    for (i, k, h) in kategorien {
        let Some(z) = f.zeilen.get_mut(*i) else {
            return Ok(false);
        };
        z.kategorie = Some(Feld {
            wert: k.clone(),
            zustand: Zustand::Gelesen,
        });
        herkunft[*i] = h.clone();
    }
    let Some(mut v) = eingang::vorschlag_aus(beleg, &f) else {
        return Ok(false);
    };
    eingang::ohne_vorsteuer_fuer_ku(ctx, &f, &mut v).await?;
    v.herkunft = herkunft;
    v.belegdaten_id = Some(record);
    v.grund = vorschlag_grund(&v, ctx.sprache);
    sqlx::query("update vorgang set vorschlag = $2 where id = $1")
        .bind(vorgang)
        .bind(crate::json(&v)?)
        .execute(ctx.db())
        .await?;
    eingang::zustand_setzen(ctx, vorgang, eingang::zustand_mit_vorschlag(&f)).await?;
    Ok(true)
}

/// The Kategorien proposed beside a question (`beside_question`) on the Belegdaten its answer left:
/// they hold while the facts of the record they rest on are the same (the answer changes a day);
/// the Herkunft per line, or None.
pub(crate) async fn carry(
    ctx: &mut Ctx,
    vorgang: Uuid,
    beleg: Uuid,
    f: &mut eingang::Felder,
) -> Result<Option<Vec<Herkunft>>, Error> {
    let v: Option<serde_json::Value> = sqlx::query_scalar("select vorschlag from vorgang where id = $1")
        .bind(vorgang)
        .fetch_one(ctx.db())
        .await?;
    let Some(v) = v.and_then(|v| serde_json::from_value::<eingang::Vorschlag>(v).ok()) else {
        return Ok(None);
    };
    let rows = &v.erfassung.belegdaten.zeilen;
    let records = eingang::verlauf(ctx, beleg).await?;
    let Some(before) = records.iter().find(|r| Some(r.id) == v.belegdaten_id) else {
        return Ok(None);
    };
    let facts = |x: &eingang::Felder| eingang::Felder {
        belegdatum: None,
        leistungsdatum: None,
        prepaid_credit: None,
        issuer_answer: None,
        ..x.clone()
    };
    let same = serde_json::to_value(facts(&before.felder)).map_err(internal)?
        == serde_json::to_value(facts(f)).map_err(internal)?;
    if v.herkunft.len() != f.zeilen.len() || rows.len() != f.zeilen.len() || !same {
        return Ok(None);
    }
    for (z, row) in f.zeilen.iter_mut().zip(rows) {
        if z.kategorie.is_none() {
            z.kategorie = row.kategorie.clone().map(|wert| Feld {
                wert,
                zustand: Zustand::Gelesen,
            });
        }
    }
    Ok(Some(v.herkunft))
}

/// Drops a proposal made beside a question (the question is withdrawn, or the Belegdaten it rests on
/// changed); true when there was one. A capture that waits in its question has no Herkunft and stays.
pub(crate) async fn drop_beside(ctx: &mut Ctx, vorgang: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query(
        "update vorgang set vorschlag = null
          where id = $1 and zustand = 'rueckfrage' and jsonb_array_length(coalesce(vorschlag->'origin', '[]')) > 0",
    )
    .bind(vorgang)
    .execute(ctx.db())
    .await?
    .rows_affected()
        > 0)
}

/// The reason of a Vorschlag in the reader's language, from where each line's Kategorie came from:
/// one sentence when all lines agree, else one per line that was decided ("Zeile 2: ..."); with a line
/// whose tax the recipient owes, the seat it presumes (Regel 2), and a rate still to choose.
pub fn vorschlag_grund(v: &eingang::Vorschlag, s: Sprache) -> Option<String> {
    let herkunft = &v.herkunft;
    let text = |h: &Herkunft| match h {
        Herkunft::Gelesen => None,
        Herkunft::Entscheidung { gruende } => Some(grund_text(Gegenstand::Beleg, gruende, s)),
        Herkunft::Gewaehlt => Some(s.pick("chosen by you", GRUND_GEWAEHLT).to_string()),
        Herkunft::AsBooked => Some(
            s.pick(
                "as booked before for this issuer",
                "wie zuvor für diesen Aussteller gebucht",
            )
            .to_string(),
        ),
    };
    let texte: Vec<Option<String>> = herkunft.iter().map(text).collect();
    let grund = if let [Some(t), rest @ ..] = texte.as_slice()
        && rest.iter().all(|x| x.as_ref() == Some(t))
    {
        t.clone()
    } else {
        let je_zeile: Vec<String> = texte
            .iter()
            .enumerate()
            .filter_map(|(i, t)| Some(format!("{} {}: {}", s.pick("line", "Zeile"), i + 1, t.as_ref()?)))
            .collect();
        je_zeile.join("; ")
    };
    if grund.is_empty() {
        return None;
    }
    let rows = &v.erfassung.belegdaten.zeilen;
    let key = |p: &str| {
        rows.iter()
            .any(|z| z.steuerschluessel.as_deref().is_some_and(|k| k.starts_with(p)))
    };
    let mut out = grund;
    if key("RC_EU_") || key("IGE_") {
        out.push_str(s.pick(
            "; presumes the issuer sits in another EU member state",
            "; setzt voraus, dass der Aussteller in einem anderen EU-Staat sitzt",
        ));
    } else if key("RC_AUSLAND_") {
        out.push_str(s.pick(
            "; presumes the issuer sits outside the EU",
            "; setzt voraus, dass der Aussteller außerhalb der EU sitzt",
        ));
    }
    if rows.iter().any(|z| {
        z.kategorie.as_deref() == Some(GOODS_FROM_EU) && z.steuerschluessel.is_none() && z.steuersatz.is_none()
    }) {
        out.push_str(s.pick(
            "; choose the German rate of the goods, 19 or 7 percent (§ 12 UStG)",
            "; wähle den deutschen Steuersatz der Ware, 19 oder 7 Prozent (§ 12 UStG)",
        ));
    }
    Some(out)
}

/// Goods from another member state: their Kategorie has a key per rate, and the invoice shows none.
pub const GOODS_FROM_EU: &str = "wareneinkauf_eu";

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VorgangPayload {
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "KategorieVorschlagErgebnis")]
#[serde(rename_all = "snake_case")]
pub enum Ergebnis {
    /// The decision port was confident: the Vorgang has a Vorschlag.
    Vorgeschlagen,
    /// It was not: the Vorgang waits with the Rückfrage.
    Rueckfrage,
    /// The Vorgang is no case for the question (booked, already proposed, a fact of the question
    /// to check).
    Nichts,
    /// A debit without Beleg whose Kategorie needs one (Vorsteuer only from a Rechnung): its
    /// Rückfrage proposes the answer beleg_folgt.
    BelegFehlt,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "KategorieVorschlagEntschieden")]
pub struct Entschieden {
    #[serde(rename = "result")]
    pub ergebnis: Ergebnis,
    /// The first of `rueckfrage_ids` (kept for older clients).
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Option<Uuid>,
    /// Every Rückfrage the decision opened or annotated (one per uncertain line of a Beleg).
    #[serde(rename = "question_ids")]
    pub rueckfrage_ids: Vec<Uuid>,
}

/// The answer of a Kategorie Rückfrage for several lines (each line's Kategorie as an input).
pub const BY_LINE: &str = "by_line";

/// The consumer of the outbox issues it after the Regeln had their turn.
pub struct KategorieVorschlagen;

impl Command for KategorieVorschlagen {
    const NAME: &'static str = "case.propose_category";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str = "Ask the decision port for the Kategorie of each line of a read case that has none: when every line is confident the answers become the proposal with its reason; otherwise a question with the closed set for each uncertain line only, and the last answer makes the split proposal (the installation only, after the Regeln).";
    type Payload = VorgangPayload;
    type Output = Entschieden;
    async fn handle(p: VorgangPayload, ctx: &mut Ctx) -> Result<Entschieden, Error> {
        nur_installation(ctx)?;
        let entscheidung = ctx.services.get::<Entscheidung>()?;
        let nichts = Entschieden {
            ergebnis: Ergebnis::Nichts,
            rueckfrage_id: None,
            rueckfrage_ids: vec![],
        };
        let beside = beside_question(ctx, p.vorgang_id).await?;
        let Some(Lage { beleg, betrieb, f, .. }) = lage(ctx, p.vorgang_id, beside).await? else {
            return Ok(nichts);
        };
        if f.zeilen.iter().all(|z| z.kategorie.is_some()) {
            return Ok(nichts);
        }
        // A gating flag of the reading holds the case for the person, also after a correction. An
        // invoice defect holds only the Vorsteuer (kb buchfuehrung/hinweise-beim-lesen-eines-
        // belegs.md: "halten nur die Vorsteuer an, nicht den Aufwand").
        let flags = crate::reading::stored_flags(ctx, beleg).await?;
        if flags
            .iter()
            .any(|c| crate::reading::flag_gates(*c) && !(beside && crate::reading::flag_is_defect(*c)))
        {
            return Ok(nichts);
        }
        let (Some(datum), Some(brutto)) = (f.belegdatum.as_ref().map(|d| d.wert), f.brutto_gesamt()) else {
            return Ok(nichts);
        };
        // The question came before the checks of the reading (eingang::abschliessen).
        if beside && eingang::held_by_the_checks(ctx, p.vorgang_id, beleg, &f).await? {
            return Ok(nichts);
        }
        let (seat, basis) = seat_for_offer(ctx, &f).await?;
        // The Kategorie persons booked for the issuer: no flag, no hold, one rate.
        let one_rate = f.zeilen.windows(2).all(|w| {
            w[0].steuersatz.as_ref().map(|s| s.wert) == w[1].steuersatz.as_ref().map(|s| s.wert)
                && offer::untaxed(&w[0]) == offer::untaxed(&w[1])
        });
        let booked = if !beside && flags.is_empty() && one_rate {
            as_booked(ctx, &f).await?
        } else {
            None
        };
        // One question per line without Kategorie, each with the closed set for its rate; a line
        // whose set is empty leaves the whole Beleg to the manual capture.
        let mut fragen = vec![];
        for (i, z) in f.zeilen.iter().enumerate().filter(|(_, z)| z.kategorie.is_none()) {
            let menge = closed_set(ctx, betrieb, datum, seat, &f, z).await?;
            if menge.is_empty() {
                return Ok(nichts);
            }
            fragen.push((i, menge));
        }
        // A word of an event and a line whose tax the recipient may owe: the question on the event,
        // no proposal (kb "Eintritt zu einer Veranstaltung: wann die Software fragt").
        if offer::event_indicated(&f) && fragen.iter().any(|(i, _)| asks_seat(seat, basis, &f.zeilen[*i])) {
            if beside {
                return Ok(nichts);
            }
            let id = event_question(ctx, p.vorgang_id).await?;
            return Ok(Entschieden {
                ergebnis: Ergebnis::Rueckfrage,
                rueckfrage_id: Some(id),
                rueckfrage_ids: vec![id],
            });
        }
        let mehrere = f.zeilen.len() > 1;
        let mut entschieden: Vec<(usize, String, Herkunft)> = vec![];
        let mut offen = vec![];
        let mut abroad = false;
        // Asked together after this loop, outside the transaction; each with what decides its answer.
        let (mut gestellt, mut gefragt) = (vec![], vec![]);
        for (i, mut menge) in fragen {
            let z = &f.zeilen[i];
            let recipient_owed = asks_seat(seat, basis, z);
            abroad |= recipient_owed;
            let as_booked = match &booked {
                Some(b) if line_key(ctx, datum, &menge, &b.category, z).await?.as_ref() == Some(&b.key) => Some(b),
                Some(b) if b.key == regeln::VST_KEINE && !recipient_owed => {
                    let ku = regeln::status(ctx, datum).await?.kleinunternehmer;
                    Some(b).filter(|b| ku && menge.iter().any(|k| k.schluessel == b.category))
                }
                _ => None,
            };
            if let Some(b) = as_booked {
                // No German tax: the same address too (kb "Frühere Kategorie als Vorschlag").
                let same_issuer = match b.same_address {
                    Some(same) => same || !offer::untaxed(z),
                    None => !recipient_owed || basis == Basis::Number,
                };
                let fits = menge.iter().any(|k| {
                    k.schluessel == b.category
                        && (seat == Seat::Domestic || !recipient_owed || offer::proposable_abroad(k))
                });
                if b.same_service && same_issuer && seat != Seat::Unknown && fits {
                    entschieden.push((i, b.category.clone(), Herkunft::AsBooked));
                    continue;
                }
            }
            // Only a number, or a note on the recipient's liability, proposes for an issuer abroad. A
            // printed state or an earlier answer narrows the answers; seat unknown: each answer names
            // the seat it presumes. None is preselected, except an insurance, which every seat leaves
            // without tax.
            let insurance = recipient_owed && offer::insurance(&f);
            let proposes = basis.proposes() && offer::described(&f);
            if recipient_owed && !proposes && !insurance {
                note_as_booked(&mut menge, as_booked);
                offen.push((i, menge, None));
                continue;
            }
            let mut texte: std::collections::BTreeMap<String, String> =
                menge.iter().map(|k| (k.schluessel.clone(), k.satz.clone())).collect();
            let mut optionen: Vec<String> = menge.iter().map(|k| k.schluessel.clone()).collect();
            if recipient_owed {
                // Without it the port could only name the nearest option.
                optionen.push(OTHER_SUPPLY.0.into());
                texte.insert(OTHER_SUPPLY.0.into(), OTHER_SUPPLY.1.into());
            }
            let mut kontext = json!({
                "aussteller": f.aussteller.as_ref().map(|a| &a.wert),
                "text": f.leistung.as_ref().map(|l| &l.wert),
                "betrag": brutto.to_string(),
                "datum": datum.to_string(),
                "waehrung": f.waehrung.as_ref().map(|w| &w.wert),
                "optionen_text": texte,
            });
            if mehrere {
                kontext["zeile"] = json!({
                    "nr": i + 1,
                    "von": f.zeilen.len(),
                    "brutto": z.brutto.as_ref().map(|b| b.wert.to_string()),
                    "steuersatz": z.steuersatz.as_ref().map(|s| s.wert.to_string()),
                });
            }
            let frage = Frage {
                frage: FRAGE.into(),
                optionen,
                kontext,
                gruende: GRUENDE.map(String::from).to_vec(),
            };
            gestellt.push((frage, json!({ "beleg_id": beleg, "line": i })));
            gefragt.push((i, menge, as_booked, recipient_owed, insurance, proposes));
        }
        let antworten = entscheidungen_fragen(ctx, &entscheidung, gestellt).await?;
        for ((i, mut menge, as_booked, recipient_owed, insurance, proposes), (entscheid, verbrauch)) in
            gefragt.into_iter().zip(antworten)
        {
            verbrauch_melden(ctx, json!({ "beleg_id": beleg }), verbrauch);
            note_as_booked(&mut menge, as_booked);
            match entscheid {
                Entscheid::Gewaehlt { option, gruende, .. }
                    if !recipient_owed
                        || (insurance && option == offer::INSURANCE)
                        || (proposes
                            && menge
                                .iter()
                                .any(|k| k.schluessel == option && offer::proposable_abroad(k))) =>
                {
                    entschieden.push((i, option, Herkunft::Entscheidung { gruende }))
                }
                _ if recipient_owed && !proposes => offen.push((i, menge, None)),
                Entscheid::Gewaehlt { option, gruende, .. } => {
                    offen.push((i, menge, Some((option, gruende))));
                }
                Entscheid::Rueckfrage { grund, beste } => {
                    tracing::info!(vorgang = %p.vorgang_id, zeile = i + 1, "decision port: {grund}");
                    offen.push((i, menge, beste));
                }
            }
        }
        // In the order of the lines, as if each had been asked in turn.
        entschieden.sort_by_key(|e| e.0);
        offen.sort_by_key(|o| o.0);
        // Several lines of an issuer abroad with different Kategorien: asked, each preselected.
        if abroad && entschieden.windows(2).any(|w| w[0].1 != w[1].1) {
            for (i, k, h) in std::mem::take(&mut entschieden) {
                let menge = closed_set(ctx, betrieb, datum, seat, &f, &f.zeilen[i]).await?;
                let gruende = match h {
                    Herkunft::Entscheidung { gruende } => gruende,
                    _ => vec![],
                };
                offen.push((i, menge, Some((k, gruende))));
            }
            offen.sort_by_key(|o| o.0);
        }
        if offen.is_empty() {
            if !vorschlag_setzen(ctx, p.vorgang_id, &entschieden).await? {
                return Ok(nichts);
            }
            if beside {
                // The question stays: its answer takes the Vorschlag along (eingang::abschliessen), and
                // asks about a possible asset after it, on the Belegdaten it left.
                eingang::zustand_setzen(ctx, p.vorgang_id, "rueckfrage").await?;
                return Ok(Entschieden {
                    ergebnis: Ergebnis::Vorgeschlagen,
                    rueckfrage_id: None,
                    rueckfrage_ids: vec![],
                });
            }
            // Asked first when a line may be an asset.
            return Ok(match crate::anlage::asset_settled(ctx, p.vorgang_id).await? {
                Ok(true) => Entschieden {
                    ergebnis: Ergebnis::Vorgeschlagen,
                    rueckfrage_id: None,
                    rueckfrage_ids: vec![],
                },
                Ok(false) => nichts,
                Err(question) => Entschieden {
                    ergebnis: Ergebnis::Rueckfrage,
                    rueckfrage_id: Some(question),
                    rueckfrage_ids: vec![question],
                },
            });
        }
        // Beside another question nothing more is asked; after its answer the case comes again.
        if beside {
            return Ok(nichts);
        }
        for (i, set, best) in &mut offen {
            if asks_seat(seat, basis, &f.zeilen[*i])
                && best
                    .as_ref()
                    .is_some_and(|b| !set.iter().any(|k| k.schluessel == b.0 && offer::preselects_abroad(k)))
            {
                *best = None;
            }
        }
        let ids = open_category_questions(ctx, p.vorgang_id, &f, offen, entschieden, abroad, (seat, basis)).await?;
        Ok(Entschieden {
            ergebnis: Ergebnis::Rueckfrage,
            rueckfrage_id: ids.first().copied(),
            rueckfrage_ids: ids,
        })
    }
}

/// The answers of the question on an event of an issuer abroad without German tax, as (code, German,
/// English) (kb umsatzsteuer/reverse-charge-eingangsleistungen.md, "Eintritt zu einer Veranstaltung:
/// wann die Software fragt", Nummer 3). None is preselected; the first three make no Vorschlag.
pub const EVENT_ANSWERS: [(&str, &str, &str); 4] = [
    (
        EVENT_ORGANISER_OWES,
        "Der Veranstalter schuldet die Steuer: Eintritt zu einer Messe, einer Ausstellung, einem Kongress oder einem Seminar in Deutschland (§ 13b Abs. 6 Nr. 4 UStG)",
        "The organiser owes the tax: admission to a fair, an exhibition, a congress or a seminar in Germany (§ 13b Abs. 6 Nr. 4 UStG)",
    ),
    (
        EVENT_RECIPIENT_OWES,
        "Ich schulde die Steuer (§ 13b UStG)",
        "I owe the tax (§ 13b UStG)",
    ),
    (
        EVENT_ABROAD_ON_SITE,
        "Veranstaltung im Ausland, vor Ort besucht",
        "Event abroad, attended on site",
    ),
    (
        NOT_AN_EVENT,
        "Nichts davon: keine Veranstaltung",
        "None of these: no event",
    ),
];
/// § 13b Abs. 6 Nr. 4 UStG: no Kennzahl; without German tax shown no Vorsteuer.
pub const EVENT_ORGANISER_OWES: &str = "event_organiser_owes";
/// On site in Germany § 13b Abs. 2 Nr. 1 UStG (84/85), virtual by § 3a Abs. 2 UStG.
pub const EVENT_RECIPIENT_OWES: &str = "event_recipient_owes";
/// The place is abroad (§ 3a Abs. 3 Nr. 5 Satz 1 UStG): no Kennzahl, no § 13b UStG.
pub const EVENT_ABROAD_ON_SITE: &str = "event_abroad_on_site";
/// Back to the question on the Kategorie, without a proposal.
pub const NOT_AN_EVENT: &str = "not_an_event";
pub const EVENT_ORGANISER_OWES_NEXT: (&str, &str) = (
    "You owe no tax for this admission and no Kennzahl applies; without German tax on the invoice there is no Vorsteuer. Ask the organiser for an invoice with German tax (its tax is then Vorsteuer), or capture this one without Vorsteuer (Steuerschlüssel VST_KEINE).",
    "Für diesen Eintritt schuldest du keine Steuer, es gibt keine Kennzahl; ohne deutsche Steuer auf der Rechnung gibt es keine Vorsteuer. Fordere beim Veranstalter eine Rechnung mit deutscher Steuer an (ihre Steuer ist dann Vorsteuer), oder erfasse diese ohne Vorsteuer (Steuerschlüssel VST_KEINE).",
);
pub const EVENT_ABROAD_ON_SITE_NEXT: (&str, &str) = (
    "An admission to an event abroad attended on site is supplied there: no German tax, no Kennzahl, and foreign tax on the invoice is no Vorsteuer. Capture the invoice without Vorsteuer (Steuerschlüssel VST_KEINE).",
    "Der Eintritt zu einer Veranstaltung im Ausland mit Teilnahme vor Ort wird dort ausgeführt: keine deutsche Steuer, keine Kennzahl, und ausländische Steuer auf der Rechnung ist keine Vorsteuer. Erfasse die Rechnung ohne Vorsteuer (Steuerschlüssel VST_KEINE).",
);
pub const EVENT_RECIPIENT_OWES_NEXT: (&str, &str) = (
    "Capture the invoice with your Kategorie and the Steuerschlüssel on the net amount: participation on site in Germany RC_AUSLAND_19 (Kennzahl 84 and 85, also for an organiser in another EU member state); virtual participation RC_EU_19 for an organiser in another EU member state (Kennzahl 46 and 47), else RC_AUSLAND_19.",
    "Erfasse die Rechnung mit deiner Kategorie und dem Steuerschlüssel auf den Nettobetrag: Teilnahme vor Ort in Deutschland RC_AUSLAND_19 (Kennzahl 84 und 85, auch bei einem Veranstalter aus einem anderen EU-Staat); virtuelle Teilnahme RC_EU_19 bei einem Veranstalter aus einem anderen EU-Staat (Kennzahl 46 und 47), sonst RC_AUSLAND_19.",
);

/// Whether a code answers the question on an event.
pub fn event_answer(code: &str) -> bool {
    EVENT_ANSWERS.iter().any(|a| a.0 == code)
}

/// Opens the question on an event on the Beleg: no proposal, no preselection.
async fn event_question(ctx: &mut Ctx, vorgang: Uuid) -> Result<Uuid, Error> {
    let mut texte_de = serde_json::Map::new();
    let mut texte_en = serde_json::Map::new();
    for (code, de, en) in &EVENT_ANSWERS {
        texte_de.insert(code.to_string(), json!(de));
        texte_en.insert(code.to_string(), json!(en));
    }
    let codes: Vec<&str> = EVENT_ANSWERS.iter().map(|a| a.0).collect();
    eingang::rueckfrage_anlegen(
        ctx,
        vorgang,
        "kategorie_waehlen",
        &codes,
        json!({
            "frage_de": "Diese Rechnung nennt eine Veranstaltung und weist keine deutsche Steuer aus. Wer schuldet die Steuer?",
            "frage_en": "This invoice names an event and shows no German tax. Who owes the tax?",
            "antwort_texte": texte_de,
            "antwort_texte_de": texte_de,
            "antwort_texte_en": texte_en,
        }),
    )
    .await
}

/// An answer of EVENT_ANSWERS: the first three leave the case to the person with the next step, the
/// last asks the Kategorie as without a word of an event, without a proposal.
pub(crate) async fn event_answered(ctx: &mut Ctx, vorgang: Uuid, antwort: &str) -> Result<(), Error> {
    let next = match antwort {
        EVENT_ORGANISER_OWES => EVENT_ORGANISER_OWES_NEXT,
        EVENT_RECIPIENT_OWES => EVENT_RECIPIENT_OWES_NEXT,
        EVENT_ABROAD_ON_SITE => EVENT_ABROAD_ON_SITE_NEXT,
        _ => {
            let beleg: Option<Uuid> = sqlx::query_scalar("select id from beleg where vorgang_id = $1 limit 1")
                .bind(vorgang)
                .fetch_optional(ctx.db())
                .await?;
            let f = match beleg {
                Some(b) => eingang::verlauf(ctx, b).await?.into_iter().next().map(|d| d.felder),
                None => None,
            };
            if let Some(f) = f {
                let seat = seat_for_offer(ctx, &f).await?;
                return ask_categories(ctx, vorgang, &f, seat).await;
            }
            eingang::zustand_setzen(ctx, vorgang, "gelesen").await?;
            return Ok(());
        }
    };
    eingang::zustand_setzen(ctx, vorgang, "gelesen").await?;
    ctx.warn(antwort, next.0, next.1);
    Ok(())
}

/// The answer beside the Kategorien of an issuer abroad: no Kategorie of them fits.
pub const OTHER_SUPPLY: (&str, &str, &str) = (
    "other_supply",
    "Nichts davon (andere Leistung wie Beratung, Wartung, Fortbildung oder Veranstaltung, Werklieferung, Ware aus einem Land außerhalb der EU, steuerfreie Leistung)",
    "None of these (another service such as consulting, maintenance, training or an event, a Werklieferung, goods from outside the EU, a tax-free supply)",
);
pub const OTHER_SUPPLY_NEXT: (&str, &str) = (
    "Decuma does not book this invoice by itself: where the issuer sits and what he supplied decide whether you owe the tax. Ask the issuer for his seat (and the certificate of his Finanzamt when he says he sits in Germany) and what he supplied, then capture the invoice with the Kategorie or Steuerschlüssel that applies.",
    "Decuma bucht diese Rechnung nicht von sich aus: Der Sitz des Ausstellers und die Art der Leistung entscheiden, ob du die Steuer schuldest. Frag den Aussteller nach seinem Sitz (sitzt er nach eigener Angabe in Deutschland, auch nach der Bescheinigung seines Finanzamts) und nach der Art der Leistung, und erfasse die Rechnung dann mit der passenden Kategorie oder dem passenden Steuerschlüssel.",
);

/// The answer OTHER_SUPPLY: no Vorschlag, the case waits for the person with the next step.
pub(crate) async fn other_supply(ctx: &mut Ctx, vorgang: Uuid) -> Result<(), Error> {
    eingang::zustand_setzen(ctx, vorgang, "gelesen").await?;
    let (en, de) = OTHER_SUPPLY_NEXT;
    ctx.warn(OTHER_SUPPLY.0, en, de);
    Ok(())
}

/// Whether only a question on the day of the supply, the recipient or an invoice defect holds the
/// case: the Kategorie is proposed beside it.
async fn beside_question(ctx: &mut Ctx, vorgang: Uuid) -> Result<bool, Error> {
    use crate::reading::{QUESTION, QuestionKind as Q};
    let (zustand, held): (String, Option<serde_json::Value>) =
        sqlx::query_as("select zustand, held from vorgang where id = $1")
            .bind(vorgang)
            .fetch_optional(ctx.db())
            .await?
            .ok_or_else(|| not_found("Vorgang", "Diesen Vorgang"))?;
    let held: Vec<String> = held.and_then(|h| serde_json::from_value(h).ok()).unwrap_or_default();
    let allowed = [
        QUESTION,
        "other_recipient",
        "invoice_to_request",
        "description_too_vague",
    ];
    if zustand != "rueckfrage" || held.iter().any(|h| !allowed.contains(&h.as_str())) {
        return Ok(false);
    }
    let open: Vec<(String, Option<serde_json::Value>)> =
        sqlx::query_as("select art, bezug from rueckfrage where vorgang_id = $1 and zustand = 'offen'")
            .bind(vorgang)
            .fetch_all(ctx.db())
            .await?;
    let days = [json!(Q::MissingSupplyDate), json!(Q::SupplyDate), json!(Q::IssueDate)];
    Ok(!open.is_empty()
        && open.iter().all(|(art, bezug)| {
            let b = bezug.as_ref().unwrap_or(&serde_json::Value::Null);
            art == crate::rechnungspruefung::EMPFAENGER_RUECKFRAGE
                || (art == QUESTION && (days.contains(&b["question_kind"]) || b["invoice_defect"] == json!(true)))
        }))
}

/// The closed set of a line for the issuer's seat.
async fn closed_set(
    ctx: &mut Ctx,
    betrieb: Uuid,
    datum: chrono::NaiveDate,
    seat: Seat,
    f: &eingang::Felder,
    z: &eingang::ZeileFelder,
) -> Result<Vec<KategorieRegel>, Error> {
    let mut set = menge(
        ctx,
        betrieb,
        datum,
        |k| k.steuerschluessel.values().collect(),
        |k, r| offer::offered(k, r, seat, z),
        true,
    )
    .await?;
    if offer::untaxed(z) && seat != Seat::Domestic {
        let (_, all) = regeln::kategorien(ctx, datum).await?;
        let (_, keys) = regeln::schluessel(ctx, datum).await?;
        let formats = crate::partner::ustid_formate(ctx).await?;
        let owed = |s: &str| keys.iter().any(|r| r.schluessel == s && offer::recipient_owes(r));
        offer::complete_set(&mut set, &all, owed, (seat, offer::german_number(f, &formats)), z);
    }
    Ok(set)
}

/// The key this line would be booked with under a Kategorie of its closed set.
async fn line_key(
    ctx: &mut Ctx,
    datum: chrono::NaiveDate,
    menge: &[KategorieRegel],
    category: &str,
    z: &eingang::ZeileFelder,
) -> Result<Option<String>, Error> {
    let Some(k) = menge.iter().find(|k| k.schluessel == category) else {
        return Ok(None);
    };
    let (_, keys) = regeln::schluessel(ctx, datum).await?;
    let owes = |key: &str| keys.iter().any(|r| r.schluessel == key && offer::recipient_owes(r));
    Ok(offer::key_for(k, z.steuersatz.as_ref().map(|s| s.wert), owes).cloned())
}

/// What persons booked for the issuer of this Beleg (category_offer::as_booked).
async fn as_booked(ctx: &mut Ctx, f: &eingang::Felder) -> Result<Option<offer::AsBooked>, Error> {
    let wert = |x: &Option<Feld<String>>| x.as_ref().map(|x| x.wert.clone());
    // Of the name with any number, and of the number: two issuers of one name teach nothing.
    let booked = crate::erfassung::booked_for_issuer(
        ctx,
        wert(&f.issuer_ust_idnr).as_deref(),
        wert(&f.aussteller).as_deref(),
        true,
    )
    .await?;
    let mut rules = std::collections::BTreeMap::new();
    let mut rows = vec![];
    for v in booked {
        let Ok(d) = serde_json::from_value::<crate::erfassung::BelegdatenEingabe>(v) else {
            return Ok(None);
        };
        let Some(day) = d.belegdatum else { return Ok(None) };
        // The rule data once per day, not per Buchung.
        if let std::collections::btree_map::Entry::Vacant(e) = rules.entry(day) {
            e.insert((
                regeln::kategorien(ctx, day).await?.1,
                regeln::schluessel(ctx, day).await?.1,
            ));
        }
        let (kategorien, keys) = &rules[&day];
        for (z, r) in d
            .zeilen
            .iter()
            .zip(crate::erfassung::row_rules(kategorien, keys, &d.zeilen))
        {
            // An asset teaches no expense.
            if z.wirtschaftsgut.is_some() {
                continue;
            }
            // A row without a Kategorie or key: no one Kategorie to go by.
            let (Some(category), Some(r)) = (z.kategorie.clone(), r) else {
                return Ok(None);
            };
            rows.push(offer::BookedRow {
                ust_idnr: d.issuer_ust_idnr.clone(),
                steuernummer: d.aussteller_steuernummer.clone(),
                address: d.aussteller_anschrift.clone(),
                leistung: d.leistung.clone(),
                category,
                key: r.schluessel,
                lines: d.zeilen.len(),
            });
        }
    }
    Ok(offer::as_booked(&rows, f))
}

/// The option text of the Kategorie persons booked for the issuer before.
fn note_as_booked(menge: &mut [KategorieRegel], booked: Option<&offer::AsBooked>) {
    if let Some(b) = booked
        && let Some(k) = menge.iter_mut().find(|k| k.schluessel == b.category)
    {
        k.satz.push_str(" (für diesen Aussteller zuletzt gebucht)");
    }
}

/// The question on the Kategorie of lines without German tax after the presumed seat (printed or
/// kept) was called wrong: every answer, each with its seat.
async fn ask_untaxed(ctx: &mut Ctx, vorgang: Uuid, f: &eingang::Felder) -> Result<(), Error> {
    ask_categories(ctx, vorgang, f, (Seat::Unknown, Basis::Unknown)).await
}

/// The question on the Kategorie of the lines without one, by the seat given, without a proposal.
async fn ask_categories(
    ctx: &mut Ctx,
    vorgang: Uuid,
    f: &eingang::Felder,
    (seat, basis): (Seat, Basis),
) -> Result<(), Error> {
    let Some(datum) = f.belegdatum.as_ref().map(|d| d.wert) else {
        return Ok(());
    };
    let betrieb: Uuid = sqlx::query_scalar("select betrieb_id from vorgang where id = $1")
        .bind(vorgang)
        .fetch_one(ctx.db())
        .await?;
    let mut offen = vec![];
    for (i, z) in f.zeilen.iter().enumerate().filter(|(_, z)| z.kategorie.is_none()) {
        offen.push((i, closed_set(ctx, betrieb, datum, seat, f, z).await?, None));
    }
    open_category_questions(ctx, vorgang, f, offen, vec![], true, (seat, basis)).await?;
    Ok(())
}

/// `rueckfragen_oeffnen` for the lines of an issuer abroad or of unknown seat: the answer that none
/// fits beside the Kategorien, and the seat the question presumes (a kept one can be dropped).
#[allow(clippy::type_complexity)]
async fn open_category_questions(
    ctx: &mut Ctx,
    vorgang: Uuid,
    f: &eingang::Felder,
    offen: Vec<(usize, Vec<KategorieRegel>, Option<(String, Vec<String>)>)>,
    entschieden: Vec<(usize, String, Herkunft)>,
    abroad: bool,
    (seat, basis): (Seat, Basis),
) -> Result<Vec<Uuid>, Error> {
    if !abroad {
        return rueckfragen_oeffnen(ctx, vorgang, f, offen, entschieden, &[]).await;
    }
    let mut weitere = vec![OTHER_SUPPLY];
    if seat != Seat::Unknown {
        weitere.push(SEAT_CHANGE);
    }
    let text = match (basis, seat) {
        (_, Seat::Unknown) => (
            " Sie weist keine deutsche Steuer aus, und der Sitz des Ausstellers ist nicht erkannt: Wähle die Antwort, deren Sitz stimmt.",
            " It shows no German tax and the issuer's seat was not recognised: choose the answer whose seat is right.",
        ),
        (Basis::Number, Seat::Eu) if f.issuer_ust_idnr.is_some() => (
            " Nach der USt-IdNr. auf der Rechnung geht Decuma davon aus, dass der Aussteller in einem anderen EU-Staat sitzt.",
            " From the USt-IdNr. on the invoice Decuma presumes the issuer sits in another EU member state.",
        ),
        (b, s) => presumed_seat_text(s, b),
    };
    let ids = rueckfragen_oeffnen(ctx, vorgang, f, offen, entschieden, &weitere).await?;
    // The seat is the person's answer (`seat_question`): a program's is only kept.
    let more = json!({ "seat_unknown": seat == Seat::Unknown, SEAT_QUESTION: !basis.proposes() });
    complete_question(ctx, &ids, text, more).await?;
    Ok(ids)
}

/// The marker of a question whose answer decides the issuer's seat, in its `bezug`: only a person
/// answers or withdraws it.
pub const SEAT_QUESTION: &str = "seat_question";

/// Whether a question may only be answered by a person, since the answer decides the seat.
pub(crate) async fn seat_question(ctx: &mut Ctx, question: Uuid) -> Result<bool, Error> {
    Ok(
        sqlx::query_scalar("select coalesce(bezug->>$2, '') = 'true' from rueckfrage where id = $1")
            .bind(question)
            .bind(SEAT_QUESTION)
            .fetch_one(ctx.db())
            .await?,
    )
}

/// What a person confirms, never a program alone (kb "Keine deutsche Steuer ausgewiesen", Regeln 2
/// and 9; "Frühere Kategorie als Vorschlag"): the Kategorie as booked before; a key whose tax the
/// recipient owes when it was proposed, or when the number and the address do not show that seat; and
/// anything while the question on the seat is open. A Regel is a person's own standing decision for
/// the issuer: what was proposed beside it does not hold it, contradicting signs do. `rules`: those of
/// the booking's lines, `captured`: its Belegdaten; a correction that keeps the keys passes.
pub(crate) async fn held_for_person(
    ctx: &mut Ctx,
    beleg: Uuid,
    rules: &[Option<SchluesselRegel>],
    captured: Option<eingang::Felder>,
    replaced: Option<Uuid>,
) -> Result<Option<Error>, Error> {
    let owed: Vec<&SchluesselRegel> = rules.iter().flatten().filter(|r| offer::recipient_owes(r)).collect();
    if let Some(b) = replaced {
        let kept: Vec<String> = sqlx::query_scalar(
            "select distinct steuerschluessel from buchungszeile where buchung_id = $1 and steuerschluessel is not null",
        )
        .bind(b)
        .fetch_all(ctx.db())
        .await?;
        if owed.iter().all(|r| kept.contains(&r.schluessel)) {
            return Ok(None);
        }
    }
    let case: Option<(bool, Option<serde_json::Value>)> = sqlx::query_as(
        "select exists(select 1 from rueckfrage r where r.vorgang_id = v.id and r.zustand = 'offen' and r.bezug->>$2 = 'true'),
                v.vorschlag from beleg b join vorgang v on v.id = b.vorgang_id where b.id = $1",
    )
    .bind(beleg)
    .bind(SEAT_QUESTION)
    .fetch_optional(ctx.db())
    .await?;
    let (asked, proposal) = case.unwrap_or_default();
    if asked && replaced.is_none() {
        return Ok(Some(hold_seat(
            "where the issuer sits is asked, and a person answers it",
            "der Sitz des Ausstellers ist gefragt, und das beantwortet eine Person",
            (
                "A person answers the open question of this case.",
                "Beantworte die offene Rückfrage dieses Vorgangs.",
            ),
        )));
    }
    let confirm = (
        "A person confirms the booking of this case.",
        "Bestätige die Buchung dieses Vorgangs.",
    );
    if !matches!(ctx.actor, Actor::Regel { .. })
        && let Some(v) = proposal.and_then(|v| serde_json::from_value::<eingang::Vorschlag>(v).ok())
    {
        if v.herkunft.contains(&Herkunft::AsBooked) {
            return Ok(Some(hold_seat(
                "the Kategorie booked before for this issuer is only a proposal",
                "die früher für diesen Aussteller gebuchte Kategorie ist nur ein Vorschlag",
                confirm,
            )));
        }
        let d = &v.erfassung.belegdaten;
        let proposed = match d.belegdatum {
            Some(day) => crate::erfassung::zeilen_regeln(ctx, day, &d.zeilen).await?,
            None => vec![],
        };
        if !owed.is_empty() && proposed.iter().flatten().any(offer::recipient_owes) {
            return Ok(Some(hold_seat(
                "a Kategorie whose tax you owe as the recipient is only a proposal",
                "eine Kategorie, deren Steuer du als Leistungsempfänger schuldest, ist nur ein Vorschlag",
                confirm,
            )));
        }
    }
    if owed.is_empty() {
        return Ok(None);
    }
    let formats = crate::partner::ustid_formate(ctx).await?;
    let stored = eingang::verlauf(ctx, beleg).await?.into_iter().next().map(|d| d.felder);
    // A capture cannot state the note; the state it names counts beside the one read.
    let captured = captured.map(|mut f| {
        f.reverse_charge_note = stored.as_ref().and_then(|s| s.reverse_charge_note.clone());
        f
    });
    let signs: Vec<(Seat, Basis)> = [stored, captured]
        .iter()
        .flatten()
        .map(|f| offer::offer_seat(f, &formats))
        .collect();
    let shown = !signs.is_empty()
        && signs.iter().all(|(seat, basis)| {
            *seat != Seat::Unknown && basis.proposes() && owed.iter().all(|r| offer::key_by_seat(r, *seat, true))
        });
    Ok((!shown).then(|| {
        hold_seat(
            "the number and the address on the Beleg do not show the seat this Kategorie presumes",
            "Nummer und Anschrift auf dem Beleg zeigen den Sitz nicht, den diese Kategorie voraussetzt",
            confirm,
        )
    }))
}

fn hold_seat(en: &str, de: &str, next: (&str, &str)) -> Error {
    Error::new(Code::NeedsHuman, format!("no program books this alone: {en}"))
        .de(format!("Das bucht kein Programm allein: {de}."))
        .next(next.0)
        .next_de(next.1)
}

/// The closed set of each line as one Rückfrage `kategorie_waehlen` per Beleg (several lines: one
/// choice per line) or per line; `beste` is the preselected Kategorie with its reason codes,
/// `entschieden` the lines decided already, which wait in it until the answer makes the Vorschlag;
/// `weitere` answers for the whole Beleg beside the Kategorien (code, German, English).
#[allow(clippy::type_complexity)]
async fn rueckfragen_oeffnen(
    ctx: &mut Ctx,
    vorgang: Uuid,
    f: &eingang::Felder,
    offen: Vec<(usize, Vec<KategorieRegel>, Option<(String, Vec<String>)>)>,
    entschieden: Vec<(usize, String, Herkunft)>,
    weitere: &[(&str, &str, &str)],
) -> Result<Vec<Uuid>, Error> {
    // One question per Beleg (#132): several uncertain lines are one Rückfrage with one choice
    // per line; the confident lines wait in it until the answer makes the split Vorschlag.
    let mehrere = f.zeilen.len() > 1;
    let runde = Uuid::new_v4();
    if offen.len() > 1 {
        use crate::reading::{Choice, ChoiceInput, ChoiceInputKind};
        let inputs: Vec<ChoiceInput> = offen
            .iter()
            .map(|(i, menge, beste)| ChoiceInput {
                field: format!("zeilen.{i}.kategorie"),
                input: ChoiceInputKind::Choice,
                proposal: beste.as_ref().map(|b| b.0.clone()),
                options: menge
                    .iter()
                    .map(|k| decuma_ports::QuestionOption {
                        key: k.schluessel.clone(),
                        text_de: k.satz.clone(),
                        text_en: k.satz.clone(),
                    })
                    .collect(),
            })
            .collect();
        let nummern: Vec<String> = offen.iter().map(|(i, _, _)| (i + 1).to_string()).collect();
        let c = Choice {
            code: BY_LINE.into(),
            text_de: "Kategorie je Zeile wählen".into(),
            text_en: "Choose a Kategorie per line".into(),
            inputs,
        };
        let mut choices = vec![c];
        choices.extend(weitere.iter().map(|(code, de, en)| Choice {
            code: code.to_string(),
            text_de: de.to_string(),
            text_en: en.to_string(),
            inputs: vec![],
        }));
        let codes: Vec<&str> = choices.iter().map(|c| c.code.as_str()).collect();
        let texte_de: serde_json::Map<String, serde_json::Value> =
            choices.iter().map(|c| (c.code.clone(), json!(c.text_de))).collect();
        let texte_en: serde_json::Map<String, serde_json::Value> =
            choices.iter().map(|c| (c.code.clone(), json!(c.text_en))).collect();
        let id = eingang::rueckfrage_anlegen(
            ctx,
            vorgang,
            "kategorie_waehlen",
            &codes,
            json!({
                "frage_de": format!("Welche Kategorie passt zu den Zeilen {} dieses Belegs?", nummern.join(", ")),
                "frage_en": format!("Which Kategorie fits lines {} of this Beleg?", nummern.join(", ")),
                "choices": choices,
                "antwort_texte_de": texte_de,
                "antwort_texte_en": texte_en,
                "runde": runde,
                "zeilen_offen": offen.iter().map(|(i, _, _)| *i).collect::<Vec<_>>(),
                "entschieden": entschieden,
            }),
        )
        .await?;
        return Ok(vec![id]);
    }
    let mut ids = vec![];
    for (i, menge, beste) in offen {
        let z = &f.zeilen[i];
        let mut texte: std::collections::BTreeMap<_, _> =
            menge.iter().map(|k| (k.schluessel.as_str(), k.satz.as_str())).collect();
        texte.extend(weitere.iter().map(|(code, de, _)| (*code, *de)));
        let texte_en: std::collections::BTreeMap<_, _> = weitere.iter().map(|(code, _, en)| (*code, *en)).collect();
        let mut antworten: Vec<&str> = menge.iter().map(|k| k.schluessel.as_str()).collect();
        antworten.extend(weitere.iter().map(|w| w.0));
        let betrag = z.brutto.as_ref().map(|b| b.wert);
        let (frage_de, frage_en) = if mehrere {
            (
                format!(
                    "Welche Kategorie passt zu Zeile {} dieses Belegs{}?",
                    i + 1,
                    betrag.map(|b| format!(" ({})", crate::DE.eur(b))).unwrap_or_default()
                ),
                format!(
                    "Which Kategorie fits line {} of this Beleg{}?",
                    i + 1,
                    betrag.map(|b| format!(" ({b} EUR)")).unwrap_or_default()
                ),
            )
        } else {
            (
                "Welche Kategorie passt zu diesem Beleg?".to_string(),
                "Which Kategorie fits this Beleg?".to_string(),
            )
        };
        let id = eingang::rueckfrage_anlegen(
            ctx,
            vorgang,
            "kategorie_waehlen",
            &antworten,
            json!({
                "frage_de": frage_de,
                "frage_en": frage_en,
                "antwort_texte": texte,
                "antwort_texte_en": texte_en,
                "runde": runde,
                "zeile": i,
                "entschieden": entschieden,
                // The most probable Kategorie below the threshold, preselected for the person.
                "vorschlag": beste.map(|(k, gruende)| json!({
                    "antwort": k,
                    "kategorie": k,
                    "kategorie_text": texte.get(k.as_str()),
                    "gruende": gruende,
                })),
            }),
        )
        .await?;
        ids.push(id);
    }
    Ok(ids)
}

/// The answer of a Rückfrage `kategorie_waehlen`: the person's Kategorie for its line. When no
/// Rückfrage of the same round is open any more, the lines decided by the port and by the person
/// become the Vorschlag.
pub(crate) async fn beantworten(
    ctx: &mut Ctx,
    rueckfrage: Uuid,
    vorgang: Uuid,
    inputs: &std::collections::BTreeMap<String, String>,
) -> Result<(), Error> {
    let bezug: serde_json::Value = sqlx::query_scalar("select coalesce(bezug, '{}') from rueckfrage where id = $1")
        .bind(rueckfrage)
        .fetch_one(ctx.db())
        .await?;
    // One Rückfrage for several lines: each line's Kategorie is an input of the answer.
    if let Some(zeilen) = bezug["zeilen_offen"].as_array() {
        let mut kategorien: Vec<(usize, String, Herkunft)> =
            serde_json::from_value(bezug["entschieden"].clone()).unwrap_or_default();
        for i in zeilen.iter().filter_map(|z| z.as_u64()) {
            let i = usize::try_from(i).map_err(internal)?;
            let k = inputs
                .get(&format!("zeilen.{i}.kategorie"))
                .ok_or_else(|| internal("check_inputs requires every line"))?;
            kategorien.push((i, k.clone(), Herkunft::Gewaehlt));
        }
        if !vorschlag_setzen(ctx, vorgang, &kategorien).await? {
            return Err(validation(
                "this Vorgang can no longer take the Kategorie as a Vorschlag; capture it by hand",
                "Dieser Vorgang kann die Kategorie nicht mehr als Vorschlag übernehmen; erfasse ihn von Hand.",
            ));
        }
        return Ok(());
    }
    let runde = bezug["runde"].as_str().map(String::from);
    let rueckfragen: Vec<(Option<i64>, Option<String>, String)> = sqlx::query_as(
        "select (bezug->>'zeile')::bigint, antwort, zustand from rueckfrage
         where vorgang_id = $1 and art = 'kategorie_waehlen' and bezug->>'runde' is not distinct from $2",
    )
    .bind(vorgang)
    .bind(&runde)
    .fetch_all(ctx.db())
    .await?;
    if rueckfragen.iter().any(|r| r.2 == "offen") {
        return Ok(());
    }
    let mut kategorien: Vec<(usize, String, Herkunft)> =
        serde_json::from_value(bezug["entschieden"].clone()).unwrap_or_default();
    for (zeile, antwort, _) in rueckfragen {
        let i = usize::try_from(zeile.unwrap_or(0)).map_err(internal)?;
        kategorien.push((
            i,
            antwort.ok_or_else(|| internal("an answered Rückfrage has its answer"))?,
            Herkunft::Gewaehlt,
        ));
    }
    if !vorschlag_setzen(ctx, vorgang, &kategorien).await? {
        return Err(validation(
            "this Vorgang can no longer take the Kategorie as a Vorschlag; capture it by hand",
            "Dieser Vorgang kann die Kategorie nicht mehr als Vorschlag übernehmen; erfasse ihn von Hand.",
        ));
    }
    Ok(())
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UmsatzPayload {
    #[serde(rename = "bank_transaction_id", alias = "umsatz_id")]
    pub umsatz_id: Uuid,
}

/// The consumer of the outbox issues it for each debit whose Rückfrage `bankumsatz_ohne_beleg` is
/// open and not yet asked about, after the Regeln had their turn on `bank_transaction.received`.
pub struct BankumsatzKategorieVorschlagen;

impl Command for BankumsatzKategorieVorschlagen {
    const NAME: &'static str = "bank_transaction.propose_category";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Ask the decision port for the Kategorie of an open debit without Beleg and without candidate: a confident Kategorie that can be booked on an Eigenbeleg becomes the proposed answer kein_beleg of its question, with its reason; a Kategorie that needs a Beleg, or no confident answer, leaves the question as it is. Nothing is booked (the installation only, after the Regeln).";
    type Payload = UmsatzPayload;
    type Output = Entschieden;
    async fn handle(p: UmsatzPayload, ctx: &mut Ctx) -> Result<Entschieden, Error> {
        nur_installation(ctx)?;
        let entscheidung = ctx.services.get::<Entscheidung>()?;
        let nichts = Entschieden {
            ergebnis: Ergebnis::Nichts,
            rueckfrage_id: None,
            rueckfrage_ids: vec![],
        };
        let offen: Option<(Uuid, Uuid)> = sqlx::query_as(
            "select r.id, v.betrieb_id from bankumsatz_vorgang bv join rueckfrage r on r.vorgang_id = bv.vorgang_id
             join vorgang v on v.id = r.vorgang_id
             where bv.umsatz_id = $1 and r.art = 'bankumsatz_ohne_beleg' and r.zustand = 'offen' and r.bezug->>'entschieden' is null",
        )
        .bind(p.umsatz_id)
        .fetch_optional(ctx.db())
        .await?;
        let Some((rid, betrieb)) = offen else {
            return Ok(nichts);
        };
        // A credit is a turnover: which Kennzahl it lands in is the person's decision.
        let Some(u) = crate::abgleich::offene(ctx)
            .await?
            .into_iter()
            .find(|u| u.umsatz_id == p.umsatz_id && u.betrag < Betrag::ZERO)
        else {
            return Ok(nichts);
        };
        let tag = u.buchungstag;
        let ohne_beleg = menge(
            ctx,
            betrieb,
            tag,
            |k| k.steuerschluessel.get("0").into_iter().collect(),
            |k, r| vorschlagbar(k, r, true, false),
            false,
        )
        .await?;
        // The Kategorien that need a Beleg are options too: a confident one asks for the Beleg.
        let alle = menge(
            ctx,
            betrieb,
            tag,
            |k| k.steuerschluessel.values().collect(),
            |k, r| vorschlagbar(k, r, false, false),
            false,
        )
        .await?;
        if ohne_beleg.is_empty() {
            return Ok(nichts);
        }
        let frage = Frage {
            frage: FRAGE_BANK.into(),
            optionen: alle.iter().map(|k| k.schluessel.clone()).collect(),
            kontext: json!({
                "empfaenger": u.name,
                "text": u.verwendungszweck,
                "betrag": (-u.betrag).to_string(),
                "datum": tag.to_string(),
                "optionen_text": alle.iter().map(|k| (k.schluessel.clone(), k.satz.clone())).collect::<std::collections::BTreeMap<_, _>>(),
            }),
            gruende: GRUENDE.map(String::from).to_vec(),
        };
        let about = json!({ "umsatz_id": u.umsatz_id });
        let mut antwort = entscheidungen_fragen(ctx, &entscheidung, vec![(frage, about)]).await?;
        let (entscheid, verbrauch) = antwort.pop().ok_or_else(|| internal("no answer"))?;
        verbrauch_melden(ctx, json!({ "umsatz_id": u.umsatz_id }), verbrauch);
        let text = |k: &str| alle.iter().find(|x| x.schluessel == k).map(|x| x.satz.clone());
        let (ergebnis, vorschlag) = match entscheid {
            Entscheid::Gewaehlt { option, gruende, .. } if ohne_beleg.iter().any(|k| k.schluessel == option) => (
                Ergebnis::Vorgeschlagen,
                json!({ "antwort": "kein_beleg", "kategorie_text": text(&option), "kategorie": option, "gruende": gruende }),
            ),
            // Vorsteuer only from the Rechnung: the proposal is to bring the Beleg.
            Entscheid::Gewaehlt { option, gruende, .. } => (
                Ergebnis::BelegFehlt,
                json!({ "antwort": "beleg_folgt", "kategorie_text": text(&option), "kategorie": option, "gruende": gruende }),
            ),
            Entscheid::Rueckfrage { grund, .. } => {
                tracing::info!(umsatz = %u.umsatz_id, "decision port: {grund}");
                (Ergebnis::Rueckfrage, serde_json::Value::Null)
            }
        };
        // Asked once: the Rückfrage keeps the proposal (or none) for the person.
        sqlx::query("update rueckfrage set bezug = bezug || jsonb_build_object('entschieden', true, 'vorschlag', $2::jsonb) where id = $1")
            .bind(rid)
            .bind(vorschlag)
            .execute(ctx.db())
            .await?;
        Ok(Entschieden {
            ergebnis,
            rueckfrage_id: Some(rid),
            rueckfrage_ids: vec![rid],
        })
    }
}
