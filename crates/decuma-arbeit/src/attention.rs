//! `attention.list`: what needs attention on a Mandant, in one query, ordered by urgency. An
//! agent decides its next step from it; the app's Hinweise read its notices. Every item names the
//! Command or query to call next, or why only a person can take the step.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use decuma_commands::chain::Leer;
use decuma_commands::liste::Listenabfrage;
use decuma_commands::{Command, Ctx, Error, Kind, Sprache};
use decuma_core::Betrag;
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttentionKind {
    /// A Meldung ready for the Freigabe: a person of the Mandant gives it.
    Release,
    /// A Meldung of an ended period with a step before its Freigabe or after it (transmission).
    Filing,
    /// A Frist without a Meldung of its own here (Einkommensteuer, Bescheid, a duty of the year).
    Frist,
    /// The year-end of an ended Wirtschaftsjahr that is not locked.
    YearEnd,
    /// Open Rückfragen.
    Question,
    /// Belege not booked yet (new, read, or with a Vorschlag).
    Beleg,
    /// Bankumsätze not resolved.
    BankTransaction,
    /// A Hinweis computed from the books: it decides nothing.
    Notice,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AttentionItem")]
pub struct Item {
    pub kind: AttentionKind,
    /// What it is about and the step, in the caller's language.
    pub text: String,
    /// The Meldung (`ustva-2026-01`), the year (`2025`) or the code of a Hinweis it concerns; none
    /// for a queue.
    pub reference: Option<String>,
    pub due_on: Option<NaiveDate>,
    /// `due_on` has passed.
    pub overdue: bool,
    pub amount: Option<Betrag>,
    /// How many records the item stands for (a queue, a Hinweis of several Meldungen).
    pub count: Option<i64>,
    /// Where a Hinweis comes from: the Meldung or the year-end, by name.
    pub source: Option<String>,
    /// The Command or query to call next.
    pub next_command: String,
    /// Its payload where it is known from the item; otherwise see the tool's schema.
    pub next_payload: Option<Value>,
    /// Set when only a person takes this step (a program is answered `needs_human`): why.
    pub needs_person: Option<String>,
    /// The screen of the app for it.
    pub href: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AttentionList")]
pub struct Attention {
    /// Today in the time zone of the installation: what `overdue` compares with.
    pub today: NaiveDate,
    pub items: Vec<Item>,
}

fn t(sp: Sprache, en: impl Into<String>, de: impl Into<String>) -> String {
    match sp {
        Sprache::De => de.into(),
        _ => en.into(),
    }
}

fn item(kind: AttentionKind, text: String, next_command: &str, next_payload: Option<Value>) -> Item {
    Item {
        kind,
        text,
        reference: None,
        due_on: None,
        overdue: false,
        amount: None,
        count: None,
        source: None,
        next_command: next_command.into(),
        next_payload,
        needs_person: None,
        href: None,
    }
}

/// Query: what needs attention.
pub struct List;

impl Command for List {
    const NAME: &'static str = "attention.list";
    const DESCRIPTION: &'static str = "What needs attention on this Mandant, most urgent first: Meldungen of ended periods (overdue first, those ready for the person's Freigabe), other open Fristen, the year-end of an ended Wirtschaftsjahr, open Rückfragen, Belege not booked, Bankumsätze not resolved, and Hinweise from the Meldungen and the year-end. Each item names its due day, amount, and the Command to call next, or why only a person can take the step.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Attention;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Attention, Error> {
        let heute = ctx.heute();
        let mut items = vec![];
        meldungen(ctx, &mut items).await?;
        jahresende(ctx, &mut items).await?;
        queues(ctx, &mut items).await?;
        for i in &mut items {
            i.overdue = i.due_on.is_some_and(|d| d < heute);
        }
        // Dated items by their day (overdue ones first), then the queues and the Hinweise.
        items.sort_by_key(|i| (i.due_on.is_none(), i.due_on, i.kind));
        Ok(Attention { today: heute, items })
    }
}

/// The Meldungen of ended periods that are not done, the Fristen without a Meldung of their own,
/// and the Hinweise of the open Meldungen (the same Hinweis of several periods is one item).
async fn meldungen(ctx: &mut Ctx, items: &mut Vec<Item>) -> Result<(), Error> {
    let (heute, sp) = (ctx.heute(), ctx.sprache);
    let abfrage = Listenabfrage {
        pro_seite: Some(500),
        ..Default::default()
    };
    let zeilen = match <decuma_meldung::befehle::Liste as Command>::handle(abfrage, ctx).await {
        Ok(l) => l.liste.zeilen,
        // A Mandant without the master data of a Meldung has none.
        Err(e) if e.code != decuma_commands::Code::Internal => vec![],
        Err(e) => return Err(e),
    };
    for z in &zeilen {
        let due = z.frist.as_ref().map(|f| f.abgabe_bis);
        let ende = z.bis < heute || due.is_some_and(|d| d <= heute);
        if matches!(z.zustand.as_str(), "uebermittelt" | "entfaellt")
            || matches!(z.aktion.code.as_str(), "keiner" | "zahlen" | "erstattung")
            || !ende
        {
            continue;
        }
        let zm = z.meldung.starts_with("zm-");
        let lesen = if zm {
            "zusammenfassende_meldung.lesen"
        } else {
            "meldung.lesen"
        };
        let p = Some(json!({ "meldung": z.meldung }));
        let mut i = match z.aktion.code.as_str() {
            "freigeben" | "berichtigen" => {
                let mut i = item(
                    AttentionKind::Release,
                    String::new(),
                    if zm {
                        "zusammenfassende_meldung.freigeben"
                    } else {
                        "meldung.freigeben"
                    },
                    None,
                );
                i.needs_person = Some(t(
                    sp,
                    "A person of the Mandant releases exactly the values shown (bound to their hash); read them with the Meldung's read query and ask the person.",
                    "Eine Person des Mandanten gibt genau die angezeigten Werte frei (an ihren Hash gebunden); lies sie mit der Abfrage der Meldung und bitte die Person darum.",
                ));
                i
            }
            "uebermitteln" if !zm => item(AttentionKind::Filing, String::new(), "meldung.uebermitteln", p.clone()),
            "vorgaenge_klaeren" => item(
                AttentionKind::Filing,
                String::new(),
                "eingang.liste",
                Some(json!({ "filter": { "zustand": ["rueckfrage", "neu", "gelesen", "vorgeschlagen"] } })),
            ),
            "bankumsaetze_klaeren" => item(
                AttentionKind::Filing,
                String::new(),
                "bankumsatz.liste",
                Some(json!({ "filter": { "zustand": ["offen"] } })),
            ),
            "organkreis_beantworten" => item(AttentionKind::Filing, String::new(), "organkreis.beantworten", None),
            "steuernummer_fehlt" => item(AttentionKind::Filing, String::new(), "stammdaten.setzen", None),
            _ => item(AttentionKind::Filing, String::new(), lesen, p.clone()),
        };
        i.text = format!("{}: {}", z.bezeichnung, z.aktion.text);
        i.reference = Some(z.meldung.clone());
        i.due_on = due;
        i.amount = Some(z.betrag);
        i.href = z.aktion.href.clone();
        items.push(i);
    }
    // The Hinweise of the latest eight open Voranmeldungen (the list is newest first).
    let mut hinweise: BTreeMap<String, Item> = BTreeMap::new();
    let offen = zeilen
        .iter()
        .filter(|z| z.meldung.starts_with("ustva-") && matches!(z.zustand.as_str(), "entwurf" | "berichtigung_noetig"));
    for z in offen.take(8) {
        let p = decuma_meldung::befehle::MeldungPayload {
            meldung: z.meldung.clone(),
        };
        let Ok(m) = <decuma_meldung::befehle::Lesen as Command>::handle(p, ctx).await else {
            continue;
        };
        for h in m.hinweise {
            hinweise
                .entry(h.code.clone())
                .and_modify(|i| *i.count.get_or_insert(1) += 1)
                .or_insert_with(|| {
                    let mut i = item(
                        AttentionKind::Notice,
                        h.text,
                        "meldung.lesen",
                        Some(json!({ "meldung": z.meldung })),
                    );
                    i.reference = Some(h.code);
                    i.source = Some(z.bezeichnung.clone());
                    i.count = Some(1);
                    i.href = Some(format!("#/steuern/{}", z.meldung));
                    i
                });
        }
    }
    items.extend(hinweise.into_values());
    // Fristen without a Meldung in the list: shown when passed, today, or within 30 days.
    // ponytail: fixed 30-day horizon; a setting when someone asks for another.
    for jahr in [heute.year() - 1, heute.year()] {
        let fristen = <decuma_mandant::fristen::Liste as Command>::handle(
            decuma_mandant::fristen::ListePayload { jahr: Some(jahr) },
            ctx,
        )
        .await
        .map(|l| l.fristen)
        .unwrap_or_default();
        for f in fristen {
            let meldung = match f.meldungsart.as_str() {
                "umsatzsteuer_voranmeldung" => Some(format!("ustva-{}", f.zeitraum.kennung)),
                "zusammenfassende_meldung" => Some(format!("zm-{}", f.zeitraum.kennung)),
                _ => None,
            };
            if f.lage == decuma_mandant::fristen::Lage::Erledigt
                || meldung.is_some_and(|m| zeilen.iter().any(|z| z.meldung == m))
                || f.abgabe_bis > heute + chrono::Days::new(30)
            {
                continue;
            }
            let (next, payload) = match f.meldungsart.as_str() {
                "einkommensteuer" => (
                    "erklaerung.lesen",
                    f.zeitraum.kennung.parse::<i32>().ok().map(|j| json!({ "jahr": j })),
                ),
                "einspruchsfrist" => ("bescheid.lesen", f.bescheid_id.map(|b| json!({ "bescheid_id": b }))),
                "umsatzsteuer_voranmeldung" | "zusammenfassende_meldung" => ("meldung.liste", None),
                _ => ("pflichten.kalender", None),
            };
            let text = format!("Frist {} {}", f.meldungsart, f.zeitraum.kennung);
            let mut i = item(AttentionKind::Frist, text, next, payload);
            i.reference = Some(format!("{}-{}", f.meldungsart, f.zeitraum.kennung));
            i.due_on = Some(f.abgabe_bis);
            items.push(i);
        }
    }
    Ok(())
}

/// The year-end of each ended Wirtschaftsjahr with Buchungen that is not locked, with its next
/// step; and the Hinweise of the year-end checks of last year and this one.
async fn jahresende(ctx: &mut Ctx, items: &mut Vec<Item>) -> Result<(), Error> {
    let (heute, sp) = (ctx.heute(), ctx.sprache);
    for jahr in [heute.year() - 1, heute.year()] {
        let p = decuma_abschluss::befehle::JahrPayload { jahr };
        // A year Decuma does not close (before its books, not a Kapitalgesellschaft) has none.
        let Ok(am) = <decuma_abschluss::befehle::AbschlussArbeitsmappe as Command>::handle(p, ctx).await else {
            continue;
        };
        let jp = Some(json!({ "jahr": jahr }));
        for pr in am.pruefungen.iter().filter(|p| p.stand == "hinweis") {
            let mut i = item(
                AttentionKind::Notice,
                pr.text.clone(),
                "abschluss.arbeitsmappe",
                jp.clone(),
            );
            i.reference = Some(format!("{}-{jahr}", pr.schluessel));
            i.source = Some(format!("Jahresabschluss {jahr}"));
            i.amount = pr.betrag;
            i.href = Some(format!("#/steuern/jahresabschluss/{jahr}/vorbereiten"));
            items.push(i);
        }
        let gebucht: bool = sqlx::query_scalar("select exists(select 1 from buchung where datum between $1 and $2)")
            .bind(am.beginn)
            .bind(am.stichtag)
            .fetch_one(ctx.db())
            .await?;
        let Some(schritt) = am.naechster_schritt.clone().filter(|_| am.stichtag < heute && gebucht) else {
            continue;
        };
        let text = am
            .schritte
            .iter()
            .find(|s| s.schritt == schritt)
            .map(|s| s.text.clone())
            .unwrap_or_default();
        let termine = am.termine.as_ref();
        let (next, payload, due) = match schritt.as_str() {
            "vorbereiten" => ("abschluss.arbeitsmappe", jp.clone(), termine.map(|x| x.aufstellung)),
            "buchungen" => ("abschluss.vorschlaege", jp.clone(), termine.map(|x| x.aufstellung)),
            "bilanz" => ("jahresabschluss.aufstellen", jp.clone(), termine.map(|x| x.aufstellung)),
            "feststellen" => (
                "jahresabschluss.feststellung_vermerken",
                None,
                termine.map(|x| x.feststellung),
            ),
            "uebermitteln" => (
                "jahresabschluss.offenlegung_vermerken",
                None,
                termine.map(|x| x.offenlegung),
            ),
            _ => ("jahr.festschreiben", jp.clone(), None),
        };
        let mut i = item(
            AttentionKind::YearEnd,
            t(
                sp,
                format!("Year-end {jahr}, next step: {text}"),
                format!("Jahresabschluss {jahr}, nächster Schritt: {text}"),
            ),
            next,
            payload,
        );
        if next == "jahr.festschreiben" {
            i.needs_person = Some(t(
                sp,
                "A person of the Mandant locks the year.",
                "Eine Person des Mandanten schreibt das Jahr fest.",
            ));
        }
        i.reference = Some(jahr.to_string());
        i.due_on = due;
        i.href = Some(format!("#/steuern/jahresabschluss/{jahr}/{schritt}"));
        items.push(i);
    }
    Ok(())
}

/// The queues: open Rückfragen, Belege not booked, Bankumsätze not resolved.
async fn queues(ctx: &mut Ctx, items: &mut Vec<Item>) -> Result<(), Error> {
    let sp = ctx.sprache;
    let filter = |z: &[&str]| Listenabfrage {
        filter: BTreeMap::from([("zustand".to_string(), z.iter().map(|s| s.to_string()).collect())]),
        pro_seite: Some(500),
        ..Default::default()
    };
    let eingang = |z: &[&str]| json!({ "filter": { "zustand": z } });
    let fragen = <decuma_buchhaltung::eingang::EingangListe as Command>::handle(filter(&["rueckfrage"]), ctx).await?;
    if fragen.gesamt > 0 {
        let n = fragen.gesamt;
        let mut i = item(
            AttentionKind::Question,
            t(sp, format!("{n} open Rückfragen"), format!("{n} offene Rückfragen")),
            "eingang.liste",
            Some(eingang(&["rueckfrage"])),
        );
        i.count = Some(n as i64);
        i.href = Some("#/startseite/erledigen".into());
        items.push(i);
    }
    let offen = ["neu", "gelesen", "vorgeschlagen"];
    let belege = <decuma_buchhaltung::eingang::EingangListe as Command>::handle(filter(&offen), ctx).await?;
    if belege.gesamt > 0 {
        let n = belege.gesamt;
        let mut i = item(
            AttentionKind::Beleg,
            t(
                sp,
                format!("{n} Belege not booked yet"),
                format!("{n} Belege noch nicht gebucht"),
            ),
            "eingang.liste",
            Some(eingang(&offen)),
        );
        i.count = Some(n as i64);
        // Amounts in euro only; a Beleg in another currency keeps its own.
        i.amount = Some(
            belege
                .zeilen
                .iter()
                .filter(|z| z.waehrung.is_none())
                .filter_map(|z| z.betrag)
                .sum(),
        );
        i.href = Some("#/eingang".into());
        items.push(i);
    }
    let bank = <decuma_buchhaltung::abgleich::BankumsatzListe as Command>::handle(filter(&["offen"]), ctx).await?;
    if bank.liste.gesamt > 0 {
        let n = bank.liste.gesamt;
        let passt = bank.liste.zeilen.iter().filter(|z| z.passt).count();
        let mut i = if passt > 0 {
            item(
                AttentionKind::BankTransaction,
                t(
                    sp,
                    format!("{n} Bankumsätze not resolved, {passt} of them with exactly one fitting candidate"),
                    format!("{n} Bankumsätze nicht geklärt, {passt} davon mit genau einem passenden Gegenstück"),
                ),
                "bankumsaetze.passende_zuordnen",
                Some(json!({})),
            )
        } else {
            item(
                AttentionKind::BankTransaction,
                t(
                    sp,
                    format!("{n} Bankumsätze not resolved"),
                    format!("{n} Bankumsätze nicht geklärt"),
                ),
                "bankumsatz.liste",
                Some(json!({ "filter": { "zustand": ["offen"] } })),
            )
        };
        i.count = Some(n as i64);
        i.amount = Some(bank.summe_offen);
        i.href = Some("#/ausgaben/zahlungen".into());
        items.push(i);
    }
    Ok(())
}
