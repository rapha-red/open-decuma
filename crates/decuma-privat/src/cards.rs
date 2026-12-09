//! Cards for conversational clients (#66): the work on an Einkommensteuererklärung as typed cards a
//! client renders and acts on. Every amount on a card is the engine's; every action is an existing
//! Command with its payload; each card names the query its data comes from. No conversation, no
//! wording beyond the texts the queries already give.

use decuma_commands::{Command, Ctx, Error, Kind, Sprache};
use decuma_core::Uuid;
use decuma_einkommensteuer::interview::{self, AnswerOption};
use decuma_einkommensteuer::veranlagung::section_title;
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::{Value, json};

use crate::abruf::PrefillValueOut;
use crate::befehle::{Erklaerung, GelesenerWert, Jahr, Vorschlag, lesen};
use crate::{AngabeInfo, erklaerung_da, natuerlich, parameter};

/// The Commands a card may offer. A card leaves out an action whose Command the installation does
/// not have (a flag that is off).
pub const COMMANDS: &[&str] = &[
    "input.set",
    "tax_return.set_section",
    "notice.adopt",
    "notice.dismiss",
    "file.store",
    "beleg.deliver",
    "prefill.adopt",
];

/// The queries a card names as its source.
pub const QUERIES: &[&str] = &["tax_return.get", "tax_return.questions", "prefill.list"];

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstCards")]
pub struct Cards {
    pub cards: Vec<Card>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstCard")]
pub struct Card {
    /// The query the card's data comes from; run it again to refresh the card.
    pub query: &'static str,
    /// The Commands the card may call; none for a card that only shows.
    pub actions: Vec<Action>,
    pub body: Body,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstCardAction")]
pub struct Action {
    /// adopt, dismiss, answer, set, done, upload, deliver, link.
    pub intent: &'static str,
    pub command: &'static str,
    /// The payload as far as the card knows it.
    pub payload: Value,
    /// Where the client adds the person's input (JSON Patch "add" into `payload`); none: send as is.
    pub fill: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[schemars(rename = "EstCardBody")]
pub enum Body {
    /// A question with options: the next Merkmal of the situation.
    Choice {
        question: String,
        label: String,
        /// The Person (index in `persons` of the situation); none: the household.
        person: Option<usize>,
        multiple: bool,
        options: Vec<AnswerOption>,
        /// The options the records already suggest (indexes into `options`).
        suggested: Vec<usize>,
    },
    /// An Angabe section with its inputs; `input.set` adopts an input, `tax_return.set_section`
    /// marks the section done.
    SectionForm {
        section: String,
        /// The section's title in the caller's language.
        title: String,
        done: bool,
        inputs: Vec<SectionInput>,
    },
    /// Sections done and the estimate (Erstattung positive; none while an open point withholds it).
    Progress {
        sections_done: usize,
        sections: usize,
        estimate: Option<Decimal>,
        /// erstattung, nachzahlung, null.
        direction: String,
        /// "Schätzung nach der Formel des Gesetzes" or what it leaves out.
        label: String,
    },
    /// A Beleg the Angaben expect: missing, or read and not yet adopted.
    MissingDocument {
        /// The Beleg in words.
        label: String,
        /// Its kind in the Belegablage.
        belegart: String,
        angabe_id: Uuid,
        present: bool,
        /// What the reading recognised, as fields of the Angabe.
        read: Vec<GelesenerWert>,
    },
    /// A Hinweis with its euro effect from the engine (outcome with its proposal minus without).
    Hint {
        id: Option<Uuid>,
        code: Option<String>,
        title: String,
        text: String,
        norm: String,
        effect: Decimal,
        /// The proposed Angabe of a stored Hinweis (`tax_return.effect` takes it as `proposal`).
        proposal: Option<Vorschlag>,
    },
    /// The way to the Freigabe; the card never releases, the person does on that screen.
    ReleaseHandoff {
        href: String,
        text: String,
        meldungen: Vec<String>,
    },
    /// Values fetched from the tax administration, adopted one by one or all.
    Prefill {
        id: Uuid,
        person: Uuid,
        label: String,
        values: Vec<PrefillValueOut>,
    },
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstSectionInput")]
pub struct SectionInput {
    /// The Angabe kind (`input.set` kind).
    pub kind: &'static str,
    /// The Person, Mietobjekt, Rente or Betrieb.
    pub bezug: Option<Uuid>,
    /// The stored Angabe; none: not entered yet.
    pub id: Option<Uuid>,
    /// The fields of `werte` the section asks.
    pub fields: Vec<&'static str>,
    pub werte: Value,
}

pub struct Karten;

impl Command for Karten {
    const NAME: &'static str = "tax_return.cards";
    const DESCRIPTION: &'static str = "The Einkommensteuererklärung of the year as typed cards for a conversational client: choice, section_form, progress, missing_document, hint, release_handoff, prefill. Each card names its source query and the Commands it may call with their payloads; every amount is the engine's.";
    const KIND: Kind = Kind::Query;
    type Payload = Jahr;
    type Output = Cards;
    async fn handle(p: Jahr, ctx: &mut Ctx) -> Result<Cards, Error> {
        natuerlich(ctx).await?;
        erklaerung_da(ctx, p.jahr).await?;
        let e = lesen(ctx, p.jahr).await?;
        let mut cards = vec![progress(&e)];
        cards.extend(choice(ctx, &e).await?);
        if ctx.registry.get("prefill.list").is_some() {
            for d in crate::abruf::liste(ctx, p.jahr).await?.documents {
                cards.extend(prefill(d));
            }
        }
        cards.extend(e.belege.iter().filter_map(|b| missing_document(&e, b)));
        cards.extend(
            e.hinweise
                .iter()
                .filter(|h| h.zustand == "offen")
                .map(|h| hint(e.jahr, h)),
        );
        cards.extend(
            e.abschnitte
                .iter()
                .filter(|a| !a.erledigt)
                .filter_map(|a| section_form(&e, &a.abschnitt, ctx.sprache == Sprache::En)),
        );
        if e.einfach.naechster_schritt.code == "freigeben" {
            cards.push(Card {
                query: "tax_return.get",
                actions: vec![],
                body: Body::ReleaseHandoff {
                    href: e.einfach.naechster_schritt.href.clone(),
                    text: e.einfach.naechster_schritt.text.clone(),
                    meldungen: e.meldungen.iter().map(|m| m.meldung.clone()).collect(),
                },
            });
        }
        for c in &mut cards {
            c.actions.retain(|a| ctx.registry.get(a.command).is_some());
        }
        Ok(Cards { cards })
    }
}

fn act(intent: &'static str, command: &'static str, payload: Value, fill: Option<String>) -> Action {
    debug_assert!(COMMANDS.contains(&command), "{command} is not in cards::COMMANDS");
    Action {
        intent,
        command,
        payload,
        fill,
    }
}

fn progress(e: &Erklaerung) -> Card {
    Card {
        query: "tax_return.get",
        actions: vec![],
        body: Body::Progress {
            sections_done: e.abschnitte.iter().filter(|a| a.erledigt).count(),
            sections: e.abschnitte.len(),
            estimate: e.einfach.betrag,
            direction: e.einfach.richtung.clone(),
            label: e.schaetzung.clone(),
        },
    }
}

/// The next Merkmal of the stored situation; the answer is written into it by `input.set`.
async fn choice(ctx: &mut Ctx, e: &Erklaerung) -> Result<Option<Card>, Error> {
    let gespeichert = e.angaben.iter().rev().find(|a| a.art == "situation");
    let mut werte = gespeichert.map_or_else(|| json!({}), |a| a.werte.clone());
    let s: interview::Situation = serde_json::from_value(werte.clone()).unwrap_or_default();
    let par = parameter(ctx, e.jahr).await?;
    let Some(n) = interview::plan(&par, &s, false).map_err(crate::internal)?.next else {
        return Ok(None);
    };
    let Some(a) = interview::answer(&s, n.code, n.person) else {
        return Ok(None);
    };
    // The Person the answer belongs to exists in the situation, so the pointer's parent does.
    if let Some(i) = n.person {
        let ps = werte["persons"].as_array().cloned().unwrap_or_default();
        let n = ps.len().max(i + 1).max(e.personen.len());
        werte["persons"] = Value::Array(ps.into_iter().chain(std::iter::repeat(json!({}))).take(n).collect());
    }
    let suggested = suggested(e, n.code, n.person, &a.options);
    Ok(Some(Card {
        query: "tax_return.questions",
        actions: vec![act(
            "answer",
            "input.set",
            json!({ "year": e.jahr, "id": gespeichert.map(|a| a.id), "kind": "situation", "werte": werte }),
            Some(format!("/werte{}", a.pointer)),
        )],
        body: Body::Choice {
            question: n.code.into(),
            label: n.label,
            person: n.person,
            multiple: a.multiple,
            options: a.options,
            suggested,
        },
    }))
}

/// What the records already say: a marriage record suggests "married", a Lohnsteuerbescheinigung of
/// the Person "employee".
fn suggested(e: &Erklaerung, code: &str, person: Option<usize>, options: &[AnswerOption]) -> Vec<usize> {
    let wert = match code {
        "marital_status" if e.stamm.iter().any(|s| s.art == "ehe") => json!({ "status": "married" }),
        "income"
            if person.and_then(|i| e.personen.get(i)).is_some_and(|p| {
                e.angaben
                    .iter()
                    .any(|a| a.art == "lohnsteuerbescheinigung" && a.bezug == Some(p.id))
            }) =>
        {
            json!({ "kind": "employee" })
        }
        _ => return vec![],
    };
    options.iter().position(|o| o.value == wert).into_iter().collect()
}

fn missing_document(e: &Erklaerung, b: &crate::befehle::BelegErwartet) -> Option<Card> {
    let offen = !b.da || b.gelesen.iter().any(|g| !g.uebernommen);
    let a = e.angaben.iter().find(|a| a.id == b.angabe_id)?;
    if !offen {
        return None;
    }
    let payload = |werte: Value, herkunft: Option<&str>| {
        json!({ "year": e.jahr, "id": a.id, "kind": a.art, "bezug": a.bezug, "werte": werte,
                "beleg_ids": a.beleg_ids, "origin": herkunft })
    };
    let mut actions = vec![
        act(
            "upload",
            "file.store",
            json!({ "media_type": "application/pdf", "content": "" }),
            Some("/content".into()),
        ),
        act(
            "deliver",
            "beleg.deliver",
            json!({ "channel": "app", "pages": [] }),
            Some("/pages/-".into()),
        ),
        act(
            "link",
            "input.set",
            payload(a.werte.clone(), None),
            Some("/beleg_ids/-".into()),
        ),
    ];
    if b.gelesen.iter().any(|g| !g.uebernommen) {
        let mut werte = a.werte.clone();
        for g in &b.gelesen {
            werte[&g.feld] = json!(g.wert);
        }
        actions.push(act("adopt", "input.set", payload(werte, Some("beleg")), None));
    }
    Some(Card {
        query: "tax_return.get",
        actions,
        body: Body::MissingDocument {
            label: b.art.clone(),
            belegart: b.belegart.clone(),
            angabe_id: b.angabe_id,
            present: b.da,
            read: b.gelesen.clone(),
        },
    })
}

fn hint(jahr: i32, h: &crate::befehle::Hinweis) -> Card {
    let mut actions = vec![];
    if let Some(id) = h.id {
        actions.push(act("adopt", "notice.adopt", json!({ "id": id }), None));
    }
    actions.push(act(
        "dismiss",
        "notice.dismiss",
        json!({ "year": jahr, "id": h.id, "code": h.code }),
        None,
    ));
    Card {
        query: "tax_return.get",
        actions,
        body: Body::Hint {
            id: h.id,
            code: h.code.clone(),
            title: h.titel.clone(),
            text: h.text.clone(),
            norm: h.norm.clone(),
            effect: h.wirkung,
            proposal: h.vorschlag.clone(),
        },
    }
}

/// Section, Angabe kind, the `art` of an aufwand, the fields of `werte` the section asks
/// (contract: docs app-vertrag, "Records").
const FORMS: &[(&str, &str, Option<&str>, &[&str])] = &[
    (
        "arbeit",
        "lohnsteuerbescheinigung",
        None,
        &[
            "bruttoarbeitslohn",
            "lohnsteuer",
            "solidaritaetszuschlag",
            "kirchensteuer",
            "arbeitgeber_fahrten",
            "rv_arbeitgeber",
            "rv_arbeitnehmer",
            "kv",
            "pv",
            "av",
        ],
    ),
    (
        "wege",
        "arbeit",
        None,
        &[
            "entfernung_km",
            "arbeitstage",
            "kraftwagen",
            "ticketkosten",
            "tage_zu_hause",
        ],
    ),
    (
        "arbeitsmittel",
        "arbeit",
        None,
        &[
            "arbeitsmittel",
            "fortbildung",
            "kontofuehrung",
            "union_dues",
            "weitere_werbungskosten",
        ],
    ),
    (
        "vorsorge",
        "vorsorge",
        None,
        &["basisrente", "kv", "krankengeldanspruch", "pv"],
    ),
    (
        "vorsorge",
        "aufwand",
        Some("sonstige_vorsorge"),
        &["betrag", "insurance"],
    ),
    (
        "kinder",
        "aufwand",
        Some("kinderbetreuung"),
        &["betrag", "kind", "provider", "from", "to"],
    ),
    ("spenden", "aufwand", Some("spende"), &["betrag", "recipient"]),
    (
        "spenden",
        "vorsorge",
        None,
        &["kirchensteuer_gezahlt", "kirchensteuer_erstattet"],
    ),
    ("haushalt", "aufwand", Some("handwerker"), &["betrag", "ueberweisung"]),
    (
        "haushalt",
        "aufwand",
        Some("haushaltsnahe_dienstleistung"),
        &["betrag", "ueberweisung"],
    ),
    ("agb", "aufwand", Some("krankheitskosten"), &["betrag"]),
    (
        "vermietung",
        "mietobjekt_jahr",
        None,
        &[
            "miete",
            "umlagen",
            "zinsen",
            "umgelegte_kosten",
            "nicht_umgelegte_kosten",
            "sonstige_kosten",
        ],
    ),
    ("renten", "rente_jahr", None, &["jahresbetrag", "anpassungsbetrag"]),
    ("betriebe", "gewinn", None, &["gewinn", "hebesatz"]),
];

/// An open section with one input per Angabe it holds, or an empty one per Person, Mietobjekt,
/// Rente or Betrieb (household costs: one) where none is entered yet.
fn section_form(e: &Erklaerung, section: &str, english: bool) -> Option<Card> {
    let mut inputs = vec![];
    for (_, kind, art, fields) in FORMS.iter().filter(|f| f.0 == section) {
        let bezuege: Vec<Option<Uuid>> = match *kind {
            "aufwand" => vec![None],
            "mietobjekt_jahr" => stamm(e, "mietobjekt"),
            "rente_jahr" => stamm(e, "rente"),
            "gewinn" => stamm(e, "betrieb"),
            _ => e.personen.iter().map(|p| Some(p.id)).collect(),
        };
        let passt = |a: &&AngabeInfo| a.art == *kind && art.is_none_or(|x| a.werte["art"] == x);
        for bezug in bezuege {
            let da: Vec<&AngabeInfo> = e
                .angaben
                .iter()
                .filter(passt)
                .filter(|a| *kind == "aufwand" || a.bezug == bezug)
                .collect();
            if da.is_empty() {
                inputs.push(SectionInput {
                    kind,
                    bezug,
                    id: None,
                    fields: fields.to_vec(),
                    werte: art.map_or_else(|| json!({}), |x| json!({ "art": x })),
                });
            }
            inputs.extend(da.into_iter().map(|a| SectionInput {
                kind,
                bezug: a.bezug,
                id: Some(a.id),
                fields: fields.to_vec(),
                werte: a.werte.clone(),
            }));
        }
    }
    if inputs.is_empty() {
        return None;
    }
    let mut actions: Vec<Action> = inputs
        .iter()
        .map(|i| {
            act(
                "set",
                "input.set",
                json!({ "year": e.jahr, "id": i.id, "kind": i.kind, "bezug": i.bezug, "werte": i.werte }),
                Some("/werte".into()),
            )
        })
        .collect();
    actions.push(act(
        "done",
        "tax_return.set_section",
        json!({ "year": e.jahr, "abschnitt": section, "done": true }),
        None,
    ));
    Some(Card {
        query: "tax_return.get",
        actions,
        body: Body::SectionForm {
            section: section.into(),
            title: section_title(section, english).unwrap_or(section).into(),
            done: false,
            inputs,
        },
    })
}

fn stamm(e: &Erklaerung, art: &str) -> Vec<Option<Uuid>> {
    let id = |s: &crate::Satz| if art == "betrieb" { s.bezug } else { Some(s.id) };
    e.stamm.iter().filter(|s| s.art == art).map(id).collect()
}

fn prefill(d: crate::abruf::PrefillDocument) -> Option<Card> {
    let offen: Vec<&PrefillValueOut> = d
        .values
        .iter()
        .filter(|v| v.wert.input_field.is_some() && !v.adopted)
        .collect();
    if offen.is_empty() {
        return None;
    }
    let mut actions: Vec<Action> = offen
        .iter()
        .map(|v| {
            act(
                "adopt",
                "prefill.adopt",
                json!({ "id": d.id, "fields": [v.wert.field] }),
                None,
            )
        })
        .collect();
    actions.push(act("adopt", "prefill.adopt", json!({ "id": d.id }), None));
    Some(Card {
        query: "prefill.list",
        actions,
        body: Body::Prefill {
            id: d.id,
            person: d.person,
            label: d.label,
            values: d.values,
        },
    })
}

/// One card of every kind with synthetic values, for a client's tests without an instance.
pub fn fake() -> Cards {
    let id = Uuid::nil();
    let hint_proposal = Vorschlag {
        art: "arbeit".into(),
        bezug: Some(id),
        werte: json!({ "tage_zu_hause": 50 }),
    };
    let e = |s: &str| s.parse::<Decimal>().unwrap_or_default();
    let card = |query, actions, body| Card { query, actions, body };
    Cards {
        cards: vec![
            card(
                "tax_return.get",
                vec![],
                Body::Progress {
                    sections_done: 3,
                    sections: 9,
                    estimate: Some(e("1250.00")),
                    direction: "erstattung".into(),
                    label: "Schätzung nach der Formel des Gesetzes".into(),
                },
            ),
            card(
                "tax_return.questions",
                vec![act(
                    "answer",
                    "input.set",
                    json!({ "year": 2025, "kind": "situation", "werte": {} }),
                    Some("/werte/household".into()),
                )],
                Body::Choice {
                    question: "marital_status".into(),
                    label: "Familienstand".into(),
                    person: None,
                    multiple: false,
                    options: vec![
                        AnswerOption {
                            value: json!({ "status": "single" }),
                            description: None,
                        },
                        AnswerOption {
                            value: json!({ "status": "married" }),
                            description: Some("Verheiratet oder verpartnert.".into()),
                        },
                    ],
                    suggested: vec![1],
                },
            ),
            card(
                "tax_return.get",
                vec![act(
                    "set",
                    "input.set",
                    json!({ "year": 2025, "kind": "aufwand", "werte": { "art": "spende" } }),
                    Some("/werte".into()),
                )],
                Body::SectionForm {
                    section: "spenden".into(),
                    title: "Spenden und Kirchensteuer".into(),
                    done: false,
                    inputs: vec![SectionInput {
                        kind: "aufwand",
                        bezug: None,
                        id: None,
                        fields: vec!["betrag", "recipient"],
                        werte: json!({ "art": "spende" }),
                    }],
                },
            ),
            card(
                "tax_return.get",
                vec![act(
                    "deliver",
                    "beleg.deliver",
                    json!({ "channel": "app", "pages": [] }),
                    Some("/pages/-".into()),
                )],
                Body::MissingDocument {
                    label: "Lohnsteuerbescheinigung".into(),
                    belegart: "lohnsteuerbescheinigung".into(),
                    angabe_id: id,
                    present: false,
                    read: vec![],
                },
            ),
            card(
                "tax_return.get",
                vec![act("adopt", "notice.adopt", json!({ "id": id }), None)],
                Body::Hint {
                    id: Some(id),
                    code: None,
                    title: "Homeoffice".into(),
                    text: "Homeoffice".into(),
                    norm: "§ 4 Abs. 5 Satz 1 Nr. 6c EStG".into(),
                    effect: e("120.00"),
                    proposal: Some(hint_proposal),
                },
            ),
            card(
                "tax_return.get",
                vec![],
                Body::ReleaseHandoff {
                    href: "#/steuern/est-2025/freigabe".into(),
                    text: "Prüfen und freigeben".into(),
                    meldungen: vec!["est-2025".into()],
                },
            ),
            card(
                "prefill.list",
                vec![act("adopt", "prefill.adopt", json!({ "id": id }), None)],
                Body::Prefill {
                    id,
                    person: id,
                    label: "Lohnsteuerbescheinigung".into(),
                    values: vec![],
                },
            ),
        ],
    }
}
