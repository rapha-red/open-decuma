//! `attention.list`: what needs attention on a Mandant, in one query, ordered by urgency. An
//! agent decides its next step from it; the app's Hinweise read its notices. Every item names the
//! Command or query to call next, or why only a person can take the step.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use decuma_commands::liste::Listenabfrage;
use decuma_commands::{Command, Ctx, Error, Kind, Sprache};
use decuma_core::Betrag;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttentionKind {
    /// A Meldung ready for the Freigabe: a person of the Mandant gives it.
    Release,
    /// A Meldung of an ended period (Voranmeldung, Zusammenfassende Meldung, Lohnsteuer-Anmeldung)
    /// with a step before its Freigabe or after it (transmission).
    Filing,
    /// A Frist within the horizon that cannot be acted on yet (its period runs) or that has no
    /// Meldung here (Einkommensteuer, Bescheid, a duty of the year).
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
    /// A person of the Mandant takes or answers this step (a program is answered `needs_human`
    /// for a release, or asks the person before it records an answer that is theirs).
    pub needs_person: bool,
    /// Why a person takes it; none when `needs_person` is false.
    pub person_reason: Option<String>,
    /// The screen of the app for it.
    pub href: Option<String>,
    /// The Frist of the item, as `frist.list` gives it.
    pub frist: Option<decuma_mandant::fristen::Frist>,
    /// The state of its Meldung (entwurf, freigegeben, berichtigung_noetig, ...).
    pub state: Option<String>,
    /// The code of the Meldung's next step (freigeben, uebermitteln, vorgaenge_klaeren, ...).
    pub step: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "AttentionListPayload")]
#[serde(deny_unknown_fields)]
pub struct Payload {
    /// Days ahead a Frist is listed before it can be acted on, 0 to 400 (default 30).
    #[serde(default)]
    pub horizon_days: Option<u32>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "AttentionList")]
pub struct Attention {
    /// Today in the time zone of the installation: what `overdue` compares with.
    pub today: NaiveDate,
    pub items: Vec<Item>,
}

/// `n` with the singular or plural noun.
fn zahl(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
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
        needs_person: false,
        person_reason: None,
        href: None,
        frist: None,
        state: None,
        step: None,
    }
}

/// Whether this Actor may run the query `name` itself: the same check as a direct call (a team
/// member without "Sieht Lohn" reads no payroll). A sub-query it may not run adds no item.
async fn erlaubt(ctx: &mut Ctx, name: &str) -> Result<bool, Error> {
    let registry = ctx.registry.clone();
    let Some(entry) = registry.get(name) else {
        return Ok(false);
    };
    let (policy, actor, target) = (ctx.policy.clone(), ctx.actor.clone(), ctx.target);
    Ok(policy.abfrage_erlaubt(ctx.db(), &actor, target, entry).await.is_ok())
}

fn freigabe_grund(sp: Sprache, lesen: &str) -> String {
    t(
        sp,
        format!(
            "A person of the Mandant releases exactly the values shown (bound to their hash); read them with {lesen} and ask the person."
        ),
        format!(
            "Eine Person des Mandanten gibt genau die angezeigten Werte frei (an ihren Hash gebunden); lies sie mit {lesen} und bitte die Person darum."
        ),
    )
}

impl Item {
    fn person(mut self, reason: String) -> Self {
        self.needs_person = true;
        self.person_reason = Some(reason);
        self
    }
}

/// Query: what needs attention.
pub struct List;

impl Command for List {
    const NAME: &'static str = "attention.list";
    const DESCRIPTION: &'static str = "What needs attention on this Mandant, most urgent first: Meldungen of ended periods (overdue first, those ready for the person's Freigabe), other open Fristen, the year-end of an ended Wirtschaftsjahr, open questions, Belege not booked, Bankumsätze not resolved, and Hinweise from the Meldungen and the year-end. Each item names its due day, amount, and the Command to call next, or why only a person can take the step.";
    const KIND: Kind = Kind::Query;
    type Payload = Payload;
    type Output = Attention;
    async fn handle(p: Payload, ctx: &mut Ctx) -> Result<Attention, Error> {
        let heute = ctx.heute();
        let tage = p.horizon_days.unwrap_or(30);
        if tage > 400 {
            return Err(
                Error::new(decuma_commands::Code::Validation, "horizon_days is 0 to 400")
                    .de("horizon_days liegt zwischen 0 und 400."),
            );
        }
        let horizont = heute + chrono::Days::new(tage.into());
        let mut items = vec![];
        meldungen(ctx, horizont, &mut items).await?;
        lohnsteuer(ctx, horizont, &mut items).await?;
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

/// The Meldungen that are not done: of ended periods with their step, of running periods within
/// the horizon as an upcoming Frist; the Fristen without a Meldung of their own; and the Hinweise
/// of the open Meldungen of ended periods (the same Hinweis of several periods is one item).
async fn meldungen(ctx: &mut Ctx, horizont: NaiveDate, items: &mut Vec<Item>) -> Result<(), Error> {
    let (heute, sp) = (ctx.heute(), ctx.sprache);
    let abfrage = Listenabfrage {
        pro_seite: Some(500),
        ..Default::default()
    };
    let zeilen = if !erlaubt(ctx, "filing.list").await? {
        vec![]
    } else {
        match <decuma_meldung::befehle::Liste as Command>::handle(abfrage, ctx).await {
            Ok(l) => l.liste.zeilen,
            // A Mandant without the master data of a Meldung has none.
            Err(e) if e.code != decuma_commands::Code::Internal => vec![],
            Err(e) => return Err(e),
        }
    };
    for z in &zeilen {
        let due = z.frist.as_ref().map(|f| f.abgabe_bis);
        let ende = z.bis < heute || due.is_some_and(|d| d <= heute);
        if matches!(z.zustand.as_str(), "uebermittelt" | "entfaellt")
            || matches!(z.aktion.code.as_str(), "keiner" | "zahlen" | "erstattung")
            || (!ende && due.is_none_or(|d| d > horizont))
        {
            continue;
        }
        let zm = z.meldung.starts_with("zm-");
        let lesen = if zm {
            "zusammenfassende_meldung.get"
        } else {
            "filing.get"
        };
        let p = Some(json!({ "meldung": z.meldung }));
        let mut i = match z.aktion.code.as_str() {
            // Its period still runs: nothing to do yet but to know the day.
            _ if !ende => item(AttentionKind::Frist, String::new(), lesen, p.clone()),
            "freigeben" | "berichtigen" => item(
                AttentionKind::Release,
                String::new(),
                if zm {
                    "zusammenfassende_meldung.release"
                } else {
                    "filing.release"
                },
                None,
            )
            .person(freigabe_grund(sp, lesen)),
            "uebermitteln" if !zm => item(AttentionKind::Filing, String::new(), "filing.transmit", p.clone()),
            "vorgaenge_klaeren" => item(
                AttentionKind::Filing,
                String::new(),
                "inbox.list",
                Some(json!({ "filter": { "state": ["rueckfrage", "neu", "gelesen", "vorgeschlagen"] } })),
            ),
            "bankumsaetze_klaeren" => item(
                AttentionKind::Filing,
                String::new(),
                "bank_transaction.list",
                Some(json!({ "filter": { "state": ["offen"] } })),
            ),
            "organkreis_beantworten" => {
                item(AttentionKind::Filing, String::new(), "organkreis.answer", None).person(t(
                    sp,
                    "Whether the Unternehmen belongs to an Organkreis is answered by the person in the app.",
                    "Ob das Unternehmen zu einem Organkreis gehört, beantwortet die Person in der App.",
                ))
            }
            "steuernummer_fehlt" => item(AttentionKind::Filing, String::new(), "master_data.set", None),
            _ => item(AttentionKind::Filing, String::new(), lesen, p.clone()),
        };
        i.text = format!("{}: {}", z.bezeichnung, z.aktion.text);
        i.reference = Some(z.meldung.clone());
        i.due_on = due;
        i.amount = Some(z.betrag);
        i.href = z.aktion.href.clone();
        i.frist = z.frist.clone();
        i.state = Some(z.zustand.clone());
        i.step = Some(z.aktion.code.clone());
        items.push(i);
    }
    // The Hinweise of the open Voranmeldungen of ended periods, from the state the list computed.
    let mut hinweise: BTreeMap<String, Item> = BTreeMap::new();
    let offen = zeilen.iter().filter(|z| {
        z.meldung.starts_with("ustva-")
            && z.bis < heute
            && matches!(z.zustand.as_str(), "entwurf" | "berichtigung_noetig")
    });
    for z in offen {
        for h in z.hinweise.iter().cloned() {
            hinweise
                .entry(h.code.clone())
                .and_modify(|i| *i.count.get_or_insert(1) += 1)
                .or_insert_with(|| {
                    let mut i = item(
                        AttentionKind::Notice,
                        h.text,
                        "filing.get",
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
    // Fristen without a Meldung in the list: shown when passed, today, or within the horizon.
    if !erlaubt(ctx, "frist.list").await? {
        return Ok(());
    }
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
                || f.abgabe_bis > horizont
            {
                continue;
            }
            let (next, payload) = match f.meldungsart.as_str() {
                "einkommensteuer" => (
                    "tax_return.get",
                    f.zeitraum.kennung.parse::<i32>().ok().map(|j| json!({ "year": j })),
                ),
                "einspruchsfrist" => ("bescheid.get", f.bescheid_id.map(|b| json!({ "id": b }))),
                "umsatzsteuer_voranmeldung" | "zusammenfassende_meldung" => ("filing.list", None),
                // A payment of the plan or the hint on a missing Vorauszahlungsbescheid.
                "vorauszahlung" | "steuerzahlung" | "vorauszahlungsbescheid" => {
                    ("tax_payment.plan", Some(json!({ "year": jahr })))
                }
                _ => ("obligation.calendar", None),
            };
            let text = format!("Frist {} {}", f.meldungsart, f.zeitraum.kennung);
            let mut i = item(AttentionKind::Frist, text, next, payload);
            i.reference = Some(format!("{}-{}", f.meldungsart, f.zeitraum.kennung));
            i.due_on = Some(f.abgabe_bis);
            i.frist = Some(f);
            items.push(i);
        }
    }
    Ok(())
}

/// The Lohnsteuer-Anmeldungen not done whose Frist has come or lies within the horizon (payroll:
/// only for an Actor who sees it).
async fn lohnsteuer(ctx: &mut Ctx, horizont: NaiveDate, items: &mut Vec<Item>) -> Result<(), Error> {
    if !erlaubt(ctx, "lohnsteuer_anmeldung.list").await? {
        return Ok(());
    }
    let sp = ctx.sprache;
    let p = decuma_lohn::anmeldung::ListePayload { betrieb_id: None };
    // A Mandant without payroll has none.
    let Ok(liste) = <decuma_lohn::anmeldung::ListeLesen as Command>::handle(p, ctx).await else {
        return Ok(());
    };
    for z in liste.zeilen {
        let schritt = z.naechster_schritt.code.as_str();
        if z.zustand == "uebermittelt" || matches!(schritt, "keiner" | "zahlen") || z.frist.is_none_or(|f| f > horizont)
        {
            continue;
        }
        let payload = Some(json!({ "period": z.zeitraum }));
        let mut i = match schritt {
            "freigeben" | "berichtigung" => item(
                AttentionKind::Release,
                String::new(),
                "lohnsteuer_anmeldung.release",
                None,
            )
            .person(freigabe_grund(sp, "lohnsteuer_anmeldung.get")),
            "uebermitteln" => item(
                AttentionKind::Filing,
                String::new(),
                "lohnsteuer_anmeldung.transmit",
                payload,
            ),
            _ => item(
                AttentionKind::Filing,
                String::new(),
                "lohnsteuer_anmeldung.get",
                payload,
            ),
        };
        i.text = format!("Lohnsteuer-Anmeldung {}: {}", z.zeitraum, z.naechster_schritt.text);
        i.reference = Some(z.meldung.unwrap_or_else(|| format!("lsta-{}", z.zeitraum)));
        i.due_on = z.frist;
        i.amount = z.betrag;
        i.href = Some("#/lohn/meldungen".into());
        i.state = Some(z.zustand);
        i.step = Some(z.naechster_schritt.code);
        items.push(i);
    }
    Ok(())
}

/// The year-end of each ended Wirtschaftsjahr with Buchungen that is not locked, with its next
/// step; and the Hinweise of the year-end checks of last year and this one.
async fn jahresende(ctx: &mut Ctx, items: &mut Vec<Item>) -> Result<(), Error> {
    let (heute, sp) = (ctx.heute(), ctx.sprache);
    if !erlaubt(ctx, "closing.workbook").await? {
        return Ok(());
    }
    for jahr in [heute.year() - 1, heute.year()] {
        let jp = Some(json!({ "year": jahr }));
        let hinweise = |pr: &[decuma_abschluss::befehle::Pruefung], items: &mut Vec<Item>| {
            for pr in pr.iter().filter(|p| p.stand == "hinweis") {
                let mut i = item(AttentionKind::Notice, pr.text.clone(), "closing.workbook", jp.clone());
                // The Verprobung gives one Hinweis per Steuerschlüssel: the key makes the reference unique.
                i.reference = Some(match &pr.steuerschluessel {
                    Some(k) => format!("{}-{k}-{jahr}", pr.schluessel),
                    None => format!("{}-{jahr}", pr.schluessel),
                });
                i.source = Some(format!("Jahresabschluss {jahr}"));
                i.amount = pr.betrag;
                i.href = Some(format!("#/steuern/jahresabschluss/{jahr}/vorbereiten"));
                items.push(i);
            }
        };
        // A year that still runs has no next step here, only the Hinweise of its checks: the rest
        // of the workbook is not computed (#226).
        if jahr == heute.year() {
            match decuma_abschluss::befehle::nur_pruefungen(ctx, jahr).await {
                Ok((stichtag, pr)) if stichtag >= heute => {
                    hinweise(&pr, items);
                    continue;
                }
                // A year Decuma does not close has none, as below.
                Err(_) => continue,
                Ok(_) => {}
            }
        }
        let p = decuma_abschluss::befehle::JahrPayload { jahr };
        // A year Decuma does not close (before its books, not a Kapitalgesellschaft) has none.
        let Ok(am) = <decuma_abschluss::befehle::AbschlussArbeitsmappe as Command>::handle(p, ctx).await else {
            continue;
        };
        hinweise(&am.pruefungen, items);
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
            "vorbereiten" => ("closing.workbook", jp.clone(), termine.map(|x| x.aufstellung)),
            "buchungen" => ("closing.proposals", jp.clone(), termine.map(|x| x.aufstellung)),
            "bilanz" => ("jahresabschluss.prepare", jp.clone(), termine.map(|x| x.aufstellung)),
            "feststellen" => (
                "jahresabschluss.record_feststellung",
                None,
                termine.map(|x| x.feststellung),
            ),
            "uebermitteln" => (
                "jahresabschluss.record_disclosure",
                None,
                termine.map(|x| x.offenlegung),
            ),
            _ => ("year.festschreiben", jp.clone(), None),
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
        if next == "year.festschreiben" {
            i = i.person(t(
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
        filter: BTreeMap::from([("state".to_string(), z.iter().map(|s| s.to_string()).collect())]),
        pro_seite: Some(500),
        ..Default::default()
    };
    let eingang = |z: &[&str]| json!({ "filter": { "state": z } });
    if erlaubt(ctx, "inbox.list").await? {
        eingang_queues(ctx, items, &filter, &eingang).await?;
    }
    if !erlaubt(ctx, "bank_transaction.list").await? {
        return Ok(());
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
                    format!(
                        "{} not resolved (all periods), {passt} of them with exactly one fitting candidate",
                        zahl(n, "Bankumsatz", "Bankumsätze")
                    ),
                    format!(
                        "{} nicht geklärt (alle Zeiträume), {passt} davon mit genau einem passenden Gegenstück",
                        zahl(n, "Bankumsatz", "Bankumsätze")
                    ),
                ),
                "bank_transaction.assign_matching",
                Some(json!({})),
            )
        } else {
            item(
                AttentionKind::BankTransaction,
                t(
                    sp,
                    format!("{} not resolved (all periods)", zahl(n, "Bankumsatz", "Bankumsätze")),
                    format!(
                        "{} nicht geklärt (alle Zeiträume)",
                        zahl(n, "Bankumsatz", "Bankumsätze")
                    ),
                ),
                "bank_transaction.list",
                Some(json!({ "filter": { "state": ["offen"] } })),
            )
        };
        i.count = Some(n as i64);
        i.amount = Some(bank.summe_offen);
        i.href = Some("#/ausgaben/zahlungen".into());
        items.push(i);
    }
    Ok(())
}

/// Open Rückfragen and Belege not booked, from the Eingang.
async fn eingang_queues(
    ctx: &mut Ctx,
    items: &mut Vec<Item>,
    filter: &impl Fn(&[&str]) -> Listenabfrage,
    eingang: &impl Fn(&[&str]) -> Value,
) -> Result<(), Error> {
    let sp = ctx.sprache;
    let fragen = <decuma_buchhaltung::eingang::EingangListe as Command>::handle(filter(&["rueckfrage"]), ctx).await?;
    if fragen.gesamt > 0 {
        let n = fragen.gesamt;
        let mut i = item(
            AttentionKind::Question,
            t(
                sp,
                format!("{n} open {}", if n == 1 { "Rückfrage" } else { "Rückfragen" }),
                format!(
                    "{n} {}",
                    if n == 1 {
                        "offene Rückfrage"
                    } else {
                        "offene Rückfragen"
                    }
                ),
            ),
            "inbox.list",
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
                format!("{} not booked yet", zahl(n, "Beleg", "Belege")),
                format!("{} noch nicht gebucht", zahl(n, "Beleg", "Belege")),
            ),
            "inbox.list",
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
    Ok(())
}
