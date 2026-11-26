//! A Kategorie for a read Beleg that has none (ADR 0045, #39): the decision port is asked with the
//! closed set of Kategorien the Mandant can book the Beleg under as it was read. A confident
//! answer becomes the Vorschlag of the Vorgang with its reason; anything else becomes the Rückfrage
//! `kategorie_waehlen` with the same set. Nothing is booked, and no default is ever taken. A Regel
//! that acted on the Beleg is served first by the consumer that issues this Command.

use decuma_commands::{Actor, Code, Command, Ctx, Error};
use decuma_core::{Betrag, Uuid};
use decuma_ports::{Entscheid, Entscheidung, Frage};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::eingang::{self, Feld, Zustand};
use crate::regeln::{self, KategorieRegel, satz_text};
use crate::{internal, journal, not_found, validation};

/// The question as a provider sees it; the options are the keys of the closed set.
pub const FRAGE: &str = "Which Kategorie fits this Beleg?";

/// The reason of a Vorschlag the decision port made, in one plain line.
pub const GRUND_MODELL: &str = "vorgeschlagen anhand des Belegtexts";
/// The reason of a Vorschlag a person chose from the Rückfrage.
pub const GRUND_GEWAEHLT: &str = "von dir gewählt";

/// The Kategorien a line with this rate can be booked under as read: expenses that need no
/// further fact from the person (`nachfrage`, Bewirtung), whose Steuerschlüssel is valid for the
/// Mandant on the day, is an ordinary Vorsteuer treatment (no tax owed by the recipient, no
/// Zusammenfassende Meldung: such a treatment is a decision of the person, never of a model),
/// and whose Konto exists in the Kontenplan.
async fn menge(
    ctx: &mut Ctx,
    betrieb: Uuid,
    datum: chrono::NaiveDate,
    satz: Option<Betrag>,
) -> Result<Vec<KategorieRegel>, Error> {
    let (_, kategorien) = regeln::kategorien(ctx, datum).await?;
    let plan = journal::plan(ctx, betrieb, datum, false).await?;
    let status = regeln::status(ctx, datum).await?;
    Ok(kategorien
        .into_iter()
        .filter(|k| {
            let key = match satz {
                Some(s) => k.steuerschluessel.get(&satz_text(Some(s))),
                None if k.steuerschluessel.len() == 1 => k.steuerschluessel.values().next(),
                None => None,
            };
            k.richtung == "ausgabe"
                && k.nachfrage.is_none()
                && k.schluessel != "bewirtung"
                && key.is_some_and(|key| {
                    plan.regel(key).is_ok_and(|r| {
                        r.richtung == "eingang"
                            && r.steuer_schuldet.as_deref() != Some("empfaenger")
                            && !r.zusammenfassende_meldung
                            && journal::zulassen(r, status, &plan.schluessel).is_ok()
                    }) && plan.konto_der_regel(k.konto_fuer(key)).is_ok()
                })
        })
        .collect())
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
    /// The Vorgang is no case for the question (booked, already proposed, several lines, a field
    /// to check).
    Nichts,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "KategorieVorschlagEntschieden")]
pub struct Entschieden {
    #[serde(rename = "result")]
    pub ergebnis: Ergebnis,
    #[serde(rename = "question_id")]
    pub rueckfrage_id: Option<Uuid>,
}

/// The consumer of the outbox issues it after the Regeln had their turn.
pub struct KategorieVorschlagen;

impl Command for KategorieVorschlagen {
    const NAME: &'static str = "case.propose_category";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str = "Ask the decision port for the Kategorie of a read Vorgang whose line has none: a confident answer becomes the Vorschlag with its reason, anything else a Rückfrage with the closed set (the installation only, after the Regeln).";
    type Payload = VorgangPayload;
    type Output = Entschieden;
    async fn handle(p: VorgangPayload, ctx: &mut Ctx) -> Result<Entschieden, Error> {
        if !matches!(ctx.actor, Actor::System { .. }) {
            return Err(Error::new(
                Code::NotAllowed,
                "only the installation asks the decision port for a Kategorie",
            )
            .de("Das Entscheidungsmodul fragt nur die Installation selbst an."));
        }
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
        let menge = menge(ctx, betrieb, datum, satz).await?;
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
        };
        let (entscheid, verbrauch) = entscheidung.fragen(&frage).await;
        if let Some(v) = verbrauch {
            // For metering by the embedding product, in this transaction.
            ctx.emit(
                "decision.usage",
                json!({ "beleg_id": beleg, "einheiten": v.einheiten, "kosten": v.kosten, "modell": v.modell }),
            );
        }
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
