//! A Kategorie for a read Beleg that has none, and for a debit without Beleg (ADR 0045, #39): the
//! decision port is asked with the closed set of Kategorien the Mandant can book it under. A
//! confident answer becomes a Vorschlag with its reason; anything else a Rückfrage. Nothing is
//! booked, and no default is ever taken. A Regel that acted is served first by the consumer that
//! issues these Commands.

use decuma_commands::{Actor, Code, Command, Ctx, Error, Sprache};
use decuma_core::{Betrag, Uuid};
use decuma_ports::{Entscheid, Entscheidung, Frage};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::eingang::{self, Feld, Zustand};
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

/// The reason of a Vorschlag the decision port made, in one plain line.
pub const GRUND_MODELL: &str = "vorgeschlagen anhand des Belegtexts";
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

/// Whether the decision port may propose a Kategorie booked with this Steuerschlüssel: an expense
/// that needs no further fact from the person (`nachfrage`, Bewirtung) with an ordinary input
/// treatment (no tax owed by the recipient, no Zusammenfassende Meldung: such a treatment is a
/// decision of the person, never of a model). `ohne_beleg`: the key is also allowed on an
/// Eigenbeleg (kb buchfuehrung/eigenbeleg.md, "Folgen für die Software": an Eigenbeleg over an
/// input service takes only a key without Vorsteuer or a § 13b key; § 15 Abs. 1 Satz 1 Nr. 1
/// Satz 2 UStG).
pub fn vorschlagbar(k: &KategorieRegel, r: &SchluesselRegel, ohne_beleg: bool) -> bool {
    k.richtung == "ausgabe"
        && k.nachfrage.is_none()
        && k.schluessel != "bewirtung"
        && r.richtung == "eingang"
        && r.steuer_schuldet.as_deref() != Some("empfaenger")
        && !r.zusammenfassende_meldung
        && (!ohne_beleg || r.eigenbeleg_zulaessig)
}

/// The Kategorien the port may propose on the day: `schluessel` names the Steuerschlüssel a
/// Kategorie would be booked with (one of them must pass `vorschlagbar`, be valid for the Mandant
/// that day, and have its Konto in the Kontenplan).
async fn menge(
    ctx: &mut Ctx,
    betrieb: Uuid,
    datum: chrono::NaiveDate,
    schluessel: impl Fn(&KategorieRegel) -> Vec<&String>,
    ohne_beleg: bool,
) -> Result<Vec<KategorieRegel>, Error> {
    let (_, kategorien) = regeln::kategorien(ctx, datum).await?;
    let plan = journal::plan(ctx, betrieb, datum, false).await?;
    let status = regeln::status(ctx, datum).await?;
    Ok(kategorien
        .into_iter()
        .filter(|k| {
            schluessel(k).into_iter().any(|key| {
                plan.regel(key).is_ok_and(|r| {
                    vorschlagbar(k, r, ohne_beleg) && journal::zulassen(r, status, &plan.schluessel).is_ok()
                }) && plan.konto_der_regel(k.konto_fuer(key)).is_ok()
            })
        })
        .collect())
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

/// The usage a provider reported, as the Event `entscheidung.verbrauch` in this transaction (for
/// metering by an embedding product): `bezug` names the Beleg or the Bankumsatz.
fn verbrauch_melden(ctx: &mut Ctx, bezug: serde_json::Value, v: Option<decuma_ports::Verbrauch>) {
    if let Some(v) = v {
        let mut p = json!({ "einheiten": v.einheiten, "kosten": v.kosten, "modell": v.modell });
        if let (Some(p), Some(b)) = (p.as_object_mut(), bezug.as_object()) {
            p.extend(b.clone());
        }
        ctx.emit("entscheidung.verbrauch", p);
    }
}

/// What the Vorgang's one Beleg was read as, when it is a case for the question: a Vorgang read
/// without doubt, with one line that has no Kategorie, and a debit (an expense) amount.
// ponytail: one line; a Beleg with several rates keeps the manual capture, until a question per line is needed.
/// `rueckfrage`: also while the Rückfrage `kategorie_waehlen` holds the Vorgang.
async fn lage(ctx: &mut Ctx, vorgang: Uuid, rueckfrage: bool) -> Result<Option<(Uuid, Uuid, eingang::Felder)>, Error> {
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
    let f = daten.felder;
    let brutto = f
        .brutto
        .as_ref()
        .map(|b| b.wert)
        .or(f.zeilen.first().and_then(|z| z.brutto.as_ref().map(|b| b.wert)));
    Ok(match f.zeilen.as_slice() {
        [z] if !f.zu_pruefen()
            && z.kategorie.is_none()
            && f.belegdatum.is_some()
            && brutto.is_some_and(|b| b > Betrag::ZERO) =>
        {
            Some((*beleg, betrieb, f))
        }
        _ => None,
    })
}

/// Sets the Vorschlag of a Vorgang from its reading with this Kategorie on the line, and the
/// state `vorgeschlagen`. False when the Vorgang is no case for it any more.
pub(crate) async fn vorschlag_setzen(
    ctx: &mut Ctx,
    vorgang: Uuid,
    kategorie: &str,
    grund: &str,
) -> Result<bool, Error> {
    let Some((beleg, _, mut f)) = lage(ctx, vorgang, true).await? else {
        return Ok(false);
    };
    f.zeilen[0].kategorie = Some(Feld {
        wert: kategorie.to_string(),
        zustand: Zustand::Gelesen,
    });
    let Some(mut v) = eingang::vorschlag_aus(beleg, &f) else {
        return Ok(false);
    };
    v.grund = Some(grund.to_string());
    sqlx::query("update vorgang set vorschlag = $2 where id = $1")
        .bind(vorgang)
        .bind(crate::json(&v)?)
        .execute(ctx.db())
        .await?;
    eingang::zustand_setzen(ctx, vorgang, "vorgeschlagen").await?;
    Ok(true)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VorgangPayload {
    pub vorgang_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Ergebnis {
    /// The decision port was confident: the Vorgang has a Vorschlag.
    Vorgeschlagen,
    /// It was not: the Vorgang waits with the Rückfrage.
    Rueckfrage,
    /// The Vorgang is no case for the question (booked, already proposed, several lines, a field
    /// to check).
    Nichts,
    /// A debit without Beleg whose Kategorie needs one (Vorsteuer only from a Rechnung): its
    /// Rückfrage asks for the Beleg as it is.
    BelegFehlt,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Entschieden {
    pub ergebnis: Ergebnis,
    pub rueckfrage_id: Option<Uuid>,
}

/// The consumer of the outbox issues it after the Regeln had their turn.
pub struct KategorieVorschlagen;

impl Command for KategorieVorschlagen {
    const NAME: &'static str = "vorgang.kategorie_vorschlagen";
    const DESCRIPTION: &'static str = "Ask the decision port for the Kategorie of a read Vorgang whose line has none: a confident answer becomes the Vorschlag with its reason, anything else a Rückfrage with the closed set (the installation only, after the Regeln).";
    type Payload = VorgangPayload;
    type Output = Entschieden;
    async fn handle(p: VorgangPayload, ctx: &mut Ctx) -> Result<Entschieden, Error> {
        nur_installation(ctx)?;
        let entscheidung = ctx.services.get::<Entscheidung>()?;
        let nichts = Entschieden {
            ergebnis: Ergebnis::Nichts,
            rueckfrage_id: None,
        };
        let Some((beleg, betrieb, f)) = lage(ctx, p.vorgang_id, false).await? else {
            return Ok(nichts);
        };
        let (Some(datum), Some(zeile)) = (f.belegdatum.as_ref().map(|d| d.wert), f.zeilen.first()) else {
            return Ok(nichts);
        };
        let satz = zeile.steuersatz.as_ref().map(|s| s.wert);
        let menge = menge(ctx, betrieb, datum, je_satz(satz), false).await?;
        if menge.is_empty() {
            return Ok(nichts);
        }
        let brutto = f
            .brutto
            .as_ref()
            .map(|b| b.wert)
            .or(zeile.brutto.as_ref().map(|b| b.wert))
            .ok_or_else(|| internal("lage() checked the amount"))?;
        let frage = Frage {
            frage: FRAGE.into(),
            optionen: menge.iter().map(|k| k.schluessel.clone()).collect(),
            kontext: json!({
                "aussteller": f.aussteller.as_ref().map(|a| &a.wert),
                "text": f.leistung.as_ref().map(|l| &l.wert),
                "betrag": brutto.to_string(),
                "datum": datum.to_string(),
                "waehrung": f.waehrung.as_ref().map(|w| &w.wert),
                "optionen_text": menge.iter().map(|k| (k.schluessel.clone(), k.satz.clone())).collect::<std::collections::BTreeMap<_, _>>(),
            }),
            gruende: GRUENDE.map(String::from).to_vec(),
        };
        let (entscheid, verbrauch) = entscheidung.fragen(&frage).await;
        verbrauch_melden(ctx, json!({ "beleg_id": beleg }), verbrauch);
        match entscheid {
            Entscheid::Gewaehlt { option, .. }
                if vorschlag_setzen(ctx, p.vorgang_id, &option, GRUND_MODELL).await? =>
            {
                Ok(Entschieden {
                    ergebnis: Ergebnis::Vorgeschlagen,
                    rueckfrage_id: None,
                })
            }
            other => {
                if let Entscheid::Rueckfrage { grund } = &other {
                    tracing::info!(vorgang = %p.vorgang_id, "decision port: {grund}");
                }
                let texte: std::collections::BTreeMap<_, _> =
                    menge.iter().map(|k| (k.schluessel.as_str(), k.satz.as_str())).collect();
                let antworten: Vec<&str> = menge.iter().map(|k| k.schluessel.as_str()).collect();
                let id = eingang::rueckfrage_anlegen(
                    ctx,
                    p.vorgang_id,
                    "kategorie_waehlen",
                    &antworten,
                    json!({
                        "frage_de": "Welche Kategorie passt zu diesem Beleg?",
                        "frage_en": "Which Kategorie fits this Beleg?",
                        "antwort_texte": texte,
                    }),
                )
                .await?;
                Ok(Entschieden {
                    ergebnis: Ergebnis::Rueckfrage,
                    rueckfrage_id: Some(id),
                })
            }
        }
    }
}

/// The answer of the Rückfrage `kategorie_waehlen`: the person's Kategorie becomes the Vorschlag.
pub(crate) async fn beantworten(ctx: &mut Ctx, vorgang: Uuid, kategorie: &str) -> Result<(), Error> {
    if !vorschlag_setzen(ctx, vorgang, kategorie, GRUND_GEWAEHLT).await? {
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
    pub umsatz_id: Uuid,
}

/// The consumer of the outbox issues it for each debit whose Rückfrage `bankumsatz_ohne_beleg` is
/// open and not yet asked about, after the Regeln had their turn on `bankumsaetze.eingegangen`.
pub struct BankumsatzKategorieVorschlagen;

impl Command for BankumsatzKategorieVorschlagen {
    const NAME: &'static str = "bankumsatz.kategorie_vorschlagen";
    const DESCRIPTION: &'static str = "Ask the decision port for the Kategorie of an open debit without Beleg and without candidate: a confident Kategorie that can be booked on an Eigenbeleg becomes the proposed answer kein_beleg of its Rückfrage, with its reason; a Kategorie that needs a Beleg, or no confident answer, leaves the Rückfrage as it is. Nothing is booked (the installation only, after the Regeln).";
    type Payload = UmsatzPayload;
    type Output = Entschieden;
    async fn handle(p: UmsatzPayload, ctx: &mut Ctx) -> Result<Entschieden, Error> {
        nur_installation(ctx)?;
        let entscheidung = ctx.services.get::<Entscheidung>()?;
        let nichts = Entschieden {
            ergebnis: Ergebnis::Nichts,
            rueckfrage_id: None,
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
        let ohne_beleg = menge(ctx, betrieb, tag, |k| k.steuerschluessel.get("0").into_iter().collect(), true).await?;
        // The Kategorien that need a Beleg are options too: a confident one asks for the Beleg.
        let alle = menge(ctx, betrieb, tag, |k| k.steuerschluessel.values().collect(), false).await?;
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
        let (entscheid, verbrauch) = entscheidung.fragen(&frage).await;
        verbrauch_melden(ctx, json!({ "umsatz_id": u.umsatz_id }), verbrauch);
        let (ergebnis, vorschlag) = match entscheid {
            Entscheid::Gewaehlt { option, gruende, .. } if ohne_beleg.iter().any(|k| k.schluessel == option) => (
                Ergebnis::Vorgeschlagen,
                json!({ "antwort": "kein_beleg", "kategorie": option, "gruende": gruende }),
            ),
            Entscheid::Gewaehlt { .. } => (Ergebnis::BelegFehlt, serde_json::Value::Null),
            Entscheid::Rueckfrage { grund } => {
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
        })
    }
}
