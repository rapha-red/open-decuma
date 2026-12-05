//! Einreichung von Hand: an Antrag, an Einspruch, the Fragebogen or a notification to a
//! register, prepared here and filed by the person in the official portal. States: vorbereitet,
//! freigegeben, eingereicht, then bewilligt or abgelehnt where the authority answers. The Freigabe
//! binds the hash of the prepared content; "eingereicht am" needs a valid one. Its Freigabeklasse
//! `einreichung` is a row of the Freigaberichtlinie of its own: the shipped policy asks for an
//! API-Schlüssel and the Agent, the Mandant can open it, a Regel never. Every step is an
//! insert-only row of `einreichung_schritt`.

use chrono::{DateTime, NaiveDate, Utc};
use decuma_commands::{Code, Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::zahlung::Werte;
use crate::{conflict, internal, validation};

const ARTEN: [&str; 4] = ["antrag", "einspruch", "fragebogen", "registermitteilung"];

/// The prepared content: the data as a list, the text to copy, the attachments.
#[derive(Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "EinreichungInhalt")]
#[serde(deny_unknown_fields)]
pub struct Inhalt {
    /// Label to value, in the order to enter them.
    #[serde(default)]
    pub felder: Vec<(String, String)>,
    #[serde(default)]
    pub text: String,
    /// Belege attached (ids of the Belegablage).
    #[serde(default)]
    pub anlagen: Vec<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Einreichung {
    pub id: Uuid,
    /// antrag, einspruch, fragebogen or registermitteilung.
    #[serde(rename = "kind")]
    pub art: String,
    pub formular: String,
    pub bezug: Value,
    /// vorbereitet, freigegeben, eingereicht, bewilligt or abgelehnt.
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "content")]
    pub inhalt: Inhalt,
    /// Hash of the content: what a Freigabe binds.
    pub hash: String,
    #[serde(rename = "released_at")]
    pub freigegeben_am: Option<DateTime<Utc>>,
    #[serde(rename = "submitted_on")]
    pub eingereicht_am: Option<NaiveDate>,
    pub referenz: Option<String>,
    #[serde(rename = "answer")]
    pub antwort: Option<Value>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: String,
}

struct Schritt {
    art: String,
    daten: Value,
    hash: Vec<u8>,
    am: DateTime<Utc>,
}

fn hash(i: &Inhalt) -> Vec<u8> {
    decuma_meldung::hash(&serde_json::to_value(i).expect("serialises"))
}

fn nicht_gefunden() -> Error {
    Error::new(Code::NotFound, "no such Einreichung").de("Diese Einreichung gibt es nicht.")
}

pub async fn laden(ctx: &mut Ctx, id: Uuid) -> Result<Einreichung, Error> {
    let kopf: Option<(String, String, Value)> =
        sqlx::query_as("select art, formular, bezug from einreichung where id = $1")
            .bind(id)
            .fetch_optional(ctx.db())
            .await?;
    let (art, formular, bezug) = kopf.ok_or_else(nicht_gefunden)?;
    let rows: Vec<(String, Value, Vec<u8>, DateTime<Utc>)> =
        sqlx::query_as("select art, daten, hash, am from einreichung_schritt where einreichung_id = $1 order by nr")
            .bind(id)
            .fetch_all(ctx.db())
            .await?;
    let schritte: Vec<Schritt> = rows
        .into_iter()
        .map(|(art, daten, hash, am)| Schritt { art, daten, hash, am })
        .collect();
    let letzte = |a: &str| schritte.iter().rev().find(|s| s.art == a);
    let inhalt_s = letzte("inhalt").ok_or_else(|| internal("an Einreichung without content"))?;
    let inhalt: Inhalt = serde_json::from_value(inhalt_s.daten.clone()).map_err(internal)?;
    let h = inhalt_s.hash.clone();
    let freigabe = letzte("freigabe").filter(|f| f.hash == h);
    let eingereicht = letzte("eingereicht");
    let antwort = letzte("antwort");
    let zustand = match (antwort, eingereicht, freigabe) {
        (Some(a), _, _) => a.daten["ergebnis"].as_str().unwrap_or("bewilligt").to_string(),
        (None, Some(_), _) => "eingereicht".into(),
        (None, None, Some(_)) => "freigegeben".into(),
        _ => "vorbereitet".into(),
    };
    let sp = ctx.sprache;
    let naechster_schritt = match zustand.as_str() {
        "vorbereitet" => sp.pick("Check the content and release it.", "Inhalt prüfen und freigeben"),
        "freigegeben" => sp.pick(
            "File it in the portal and record the day with the Transferticket.",
            "Im Portal einreichen und den Tag mit dem Transferticket festhalten",
        ),
        "eingereicht" => sp.pick(
            "Record the answer when it arrives.",
            "Die Antwort festhalten, wenn sie eintrifft",
        ),
        _ => sp.pick("Nothing to do.", "Nichts zu tun"),
    }
    .to_string();
    Ok(Einreichung {
        id,
        art,
        formular,
        bezug,
        zustand,
        inhalt,
        hash: hex::encode(&h),
        freigegeben_am: freigabe.map(|f| f.am),
        eingereicht_am: eingereicht.and_then(|e| e.daten["am"].as_str()?.parse().ok()),
        referenz: eingereicht.and_then(|e| e.daten["referenz"].as_str().map(String::from)),
        antwort: antwort.map(|a| a.daten.clone()),
        naechster_schritt,
    })
}

async fn schritt(ctx: &mut Ctx, id: Uuid, art: &str, daten: Value, hash: &[u8]) -> Result<(), Error> {
    let actor = serde_json::to_value(&ctx.actor).map_err(internal)?;
    sqlx::query(
        "insert into einreichung_schritt (mandant_id, id, einreichung_id, art, daten, hash, actor, am)
         values ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(ctx.target.id())
    .bind(Uuid::new_v4())
    .bind(id)
    .bind(art)
    .bind(daten)
    .bind(hash)
    .bind(actor)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(())
}

fn schon_eingereicht() -> Error {
    conflict(
        "this Einreichung is filed already",
        "Diese Einreichung ist schon eingereicht.",
        "Record the answer when it arrives.",
        "Die Antwort festhalten, wenn sie eintrifft",
    )
}

/// One attachment as the portal counts it: its PDF pages (None where not visible) and its bytes.
#[derive(Clone, Copy, Debug)]
pub struct Anhang {
    pub seiten: Option<u32>,
    pub bytes: u64,
}

/// The limits of the portal for the attachments (rule data `verwaltung anhaenge`, kb
/// verwaltung/antraege-ueber-elster.md): number, pages and size of each, size of all. A file over
/// a limit is refused before the person meets it in the portal.
pub fn anhaenge_pruefen(w: &Werte, a: &[Anhang]) -> Result<(), Error> {
    use rust_decimal::prelude::ToPrimitive;
    let mb = |k: &str| {
        (w.betrag(k) * rust_decimal::Decimal::from(1024 * 1024))
            .to_u64()
            .unwrap_or(u64::MAX)
    };
    let zu_viel = |en: String, de: String, k: &str| {
        Error::new(decuma_commands::Code::Validation, en)
            .de(format!("{de} ({})", w.norm(k).0))
            .next("Split or shrink the attachments.")
            .next_de("Anhänge teilen oder verkleinern")
    };
    let anzahl = w.ganz("anzahl");
    if a.len() > anzahl as usize {
        return Err(zu_viel(
            format!("{} attachments; the portal takes at most {anzahl}", a.len()),
            format!("{} Anhänge; das Portal nimmt höchstens {anzahl}", a.len()),
            "anzahl",
        ));
    }
    let seiten = w.ganz("seiten_je_anhang");
    let je = mb("mb_je_anhang");
    for (i, x) in a.iter().enumerate() {
        if x.seiten.is_some_and(|s| s > seiten) {
            return Err(zu_viel(
                format!("attachment {} has more than {seiten} pages", i + 1),
                format!("Anhang {} hat mehr als {seiten} Seiten", i + 1),
                "seiten_je_anhang",
            ));
        }
        if x.bytes > je {
            return Err(zu_viel(
                format!("attachment {} is larger than {} MB", i + 1, w.betrag("mb_je_anhang")),
                format!("Anhang {} ist größer als {} MB", i + 1, w.betrag("mb_je_anhang")),
                "mb_je_anhang",
            ));
        }
    }
    if a.iter().map(|x| x.bytes).sum::<u64>() > mb("mb_gesamt") {
        let g = w.betrag("mb_gesamt").to_string().replace('.', ",");
        return Err(zu_viel(
            format!("the attachments together are larger than {} MB", w.betrag("mb_gesamt")),
            format!("Die Anhänge sind zusammen größer als {g} MB"),
            "mb_gesamt",
        ));
    }
    Ok(())
}

/// Checks the attachments of a content against the limits of the portal: every Beleg is one
/// attachment, its pages and bytes the sum of its files.
async fn anlagen_pruefen(ctx: &mut Ctx, i: &Inhalt) -> Result<(), Error> {
    if i.anlagen.is_empty() {
        return Ok(());
    }
    let heute = ctx.heute();
    let w = crate::kalender::werte(ctx, "anhaenge", heute).await?;
    let mut a = vec![];
    if i.anlagen.len() <= w.ganz("anzahl") as usize {
        for id in &i.anlagen {
            let seiten: Option<Vec<Vec<u8>>> = sqlx::query_scalar("select seiten from beleg where id = $1")
                .bind(id)
                .fetch_optional(ctx.db())
                .await?;
            let seiten = seiten.ok_or_else(|| {
                Error::new(decuma_commands::Code::NotFound, "no such Beleg").de("Diesen Beleg gibt es nicht.")
            })?;
            let mut x = Anhang {
                seiten: Some(0),
                bytes: 0,
            };
            for h in seiten {
                let (typ, groesse): (String, i64) =
                    sqlx::query_as("select medientyp, groesse from datei where hash = $1")
                        .bind(&h)
                        .fetch_one(ctx.db())
                        .await?;
                x.bytes += groesse as u64;
                let n = if typ == "application/pdf" {
                    decuma_buchhaltung::pdf::seitenzahl(&decuma_buchhaltung::rechnung::datei_lesen(ctx, &h).await?)
                } else {
                    Some(1)
                };
                x.seiten = x.seiten.zip(n).map(|(a, b)| a + b);
            }
            a.push(x);
        }
    } else {
        a = vec![Anhang { seiten: None, bytes: 0 }; i.anlagen.len()];
    }
    anhaenge_pruefen(&w, &a)
}

/// Prepares an Einreichung with its content and the record it refers to (a Bescheid, a Meldung).
/// The content is prepared by the product, by a person or by an API-Schlüssel; it never files.
pub async fn anlegen(ctx: &mut Ctx, art: &str, formular: &str, bezug: Value, inhalt: &Inhalt) -> Result<Uuid, Error> {
    if !ARTEN.contains(&art) {
        return Err(validation(
            "art is antrag, einspruch, fragebogen or registermitteilung",
            "Die Art ist Antrag, Einspruch, Fragebogen oder Registermitteilung.",
        ));
    }
    if formular.trim().is_empty() {
        return Err(validation("formular is empty", "Das Formular fehlt."));
    }
    anlagen_pruefen(ctx, inhalt).await?;
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into einreichung (mandant_id, id, art, formular, bezug, erstellt_am) values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(art)
    .bind(formular)
    .bind(bezug)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    schritt(
        ctx,
        id,
        "inhalt",
        serde_json::to_value(inhalt).map_err(internal)?,
        &hash(inhalt),
    )
    .await?;
    Ok(id)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VorbereitenPayload {
    /// antrag, einspruch, fragebogen or registermitteilung.
    #[serde(rename = "kind")]
    pub art: String,
    /// The form of the portal (for example fristverlaengerung, vorauszahlung_anpassen,
    /// bankverbindung, adresse, sonstige_nachricht).
    pub formular: String,
    #[serde(default)]
    pub bezug: Option<Value>,
    #[serde(default)]
    #[serde(rename = "content")]
    pub inhalt: Inhalt,
}

pub struct Vorbereiten;

impl Command for Vorbereiten {
    const NAME: &'static str = "submission.prepare";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::Einreichung);
    const DESCRIPTION: &'static str = "Prepares an Einreichung to file by hand in an official portal (Antrag, Einspruch, Fragebogen, notification to a register): the data as a list, the text, the attachments. It is filed by the person after a Freigabe.";
    type Payload = VorbereitenPayload;
    type Output = Einreichung;
    async fn handle(p: VorbereitenPayload, ctx: &mut Ctx) -> Result<Einreichung, Error> {
        let id = anlegen(ctx, &p.art, &p.formular, p.bezug.unwrap_or(json!({})), &p.inhalt).await?;
        laden(ctx, id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EinreichungAendernPayload")]
#[serde(deny_unknown_fields)]
pub struct AendernPayload {
    pub id: Uuid,
    #[serde(rename = "content")]
    pub inhalt: Inhalt,
}

/// The text of an Einspruch to copy: the opening and, where filled in, Umfang, Begründung and Beweismittel.
pub fn einspruch_text(felder: &[(String, String)]) -> String {
    let wert = |k: &str| felder.iter().find(|(l, _)| l == k).map_or("", |(_, v)| v.trim());
    let mut text = format!("Hiermit lege ich Einspruch ein gegen den {}.", wert("Bescheid"));
    for k in ["Umfang", "Begründung", "Beweismittel"] {
        if !wert(k).is_empty() {
            text.push_str(&format!("\n\n{k}: {}", wert(k)));
        }
    }
    text
}

/// Writes a new content of an Einreichung not yet filed; a Freigabe of the earlier content lapses.
pub(crate) async fn inhalt_setzen(ctx: &mut Ctx, id: Uuid, inhalt: &Inhalt) -> Result<(), Error> {
    anlagen_pruefen(ctx, inhalt).await?;
    schritt(
        ctx,
        id,
        "inhalt",
        serde_json::to_value(inhalt).map_err(internal)?,
        &hash(inhalt),
    )
    .await
}

pub struct Aendern;

impl Command for Aendern {
    const NAME: &'static str = "submission.update";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::Einreichung);
    const DESCRIPTION: &'static str = "Changes the content of an Einreichung not yet filed (a proposal through the API is a change a person reviews); a Freigabe of the earlier content lapses.";
    type Payload = AendernPayload;
    type Output = Einreichung;
    async fn handle(p: AendernPayload, ctx: &mut Ctx) -> Result<Einreichung, Error> {
        let e = laden(ctx, p.id).await?;
        if e.eingereicht_am.is_some() {
            return Err(schon_eingereicht());
        }
        let mut inhalt = p.inhalt;
        if e.art == "einspruch" {
            inhalt.text = einspruch_text(&inhalt.felder);
        }
        inhalt_setzen(ctx, p.id, &inhalt).await?;
        laden(ctx, p.id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EinreichungFreigebenPayload")]
#[serde(deny_unknown_fields)]
pub struct FreigebenPayload {
    pub id: Uuid,
    /// `hash` of the content the person saw.
    pub hash: String,
    /// "Ich habe den Inhalt geprüft".
    #[serde(rename = "checked")]
    pub geprueft: bool,
}

pub struct Freigeben;

impl Command for Freigeben {
    const NAME: &'static str = "submission.release";
    const STEP_UP: bool = true;
    const DESCRIPTION: &'static str = "Releases exactly the content of an Einreichung (its hash) for filing in the portal. Asks for an API-Schlüssel and the Agent unless the Mandant opened the row Einreichung of the Freigaberichtlinie; never a Regel. Not for a Meldung.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Einreichung);
    const FREIGABE_ORT: Option<&'static str> = Some("#/steuern/verwaltung/antraege");
    type Payload = FreigebenPayload;
    type Output = Einreichung;
    async fn handle(p: FreigebenPayload, ctx: &mut Ctx) -> Result<Einreichung, Error> {
        let e = laden(ctx, p.id).await?;
        if e.eingereicht_am.is_some() {
            return Err(schon_eingereicht());
        }
        if p.hash != e.hash {
            return Err(conflict(
                "the content changed since you saw it",
                "Der Inhalt hat sich geändert, seit du ihn gesehen hast.",
                "Read it again and release again.",
                "Neu ansehen und erneut freigeben",
            ));
        }
        if !p.geprueft {
            return Err(validation(
                "confirm that you checked the content (geprueft: true)",
                "Bestätige, dass du den Inhalt geprüft hast.",
            ));
        }
        let h = hex::decode(&e.hash).map_err(internal)?;
        schritt(ctx, p.id, "freigabe", json!({}), &h).await?;
        laden(ctx, p.id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EingereichtPayload {
    pub id: Uuid,
    /// The day it was filed.
    pub am: NaiveDate,
    /// The Transferticket, or for a portal without one the reference it returns.
    pub referenz: String,
}

pub struct Eingereicht;

impl Command for Eingereicht {
    const NAME: &'static str = "submission.mark_as_submitted";
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Records the day an Einreichung was filed with its Transferticket or reference. Refused without a Freigabe of exactly the current content.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::Einreichung);
    type Payload = EingereichtPayload;
    type Output = Einreichung;
    async fn handle(p: EingereichtPayload, ctx: &mut Ctx) -> Result<Einreichung, Error> {
        let e = laden(ctx, p.id).await?;
        if e.eingereicht_am.is_some() {
            return Err(schon_eingereicht());
        }
        if e.freigegeben_am.is_none() {
            return Err(conflict(
                "the Einreichung has no Freigabe of its current content",
                "Die Einreichung ist in dieser Fassung nicht freigegeben.",
                "Release it (again) first.",
                "erneut freigeben",
            ));
        }
        if p.referenz.trim().is_empty() {
            return Err(validation(
                "referenz is empty: the Transferticket or the reference of the portal",
                "Das Transferticket oder die Referenz des Portals fehlt.",
            ));
        }
        if p.am > ctx.heute() {
            return Err(validation(
                "the day lies in the future",
                "Der Tag liegt in der Zukunft.",
            ));
        }
        let h = hex::decode(&e.hash).map_err(internal)?;
        schritt(
            ctx,
            p.id,
            "eingereicht",
            json!({ "am": p.am, "referenz": p.referenz.trim() }),
            &h,
        )
        .await?;
        laden(ctx, p.id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EinreichungAntwortPayload")]
#[serde(deny_unknown_fields)]
pub struct AntwortPayload {
    pub id: Uuid,
    /// bewilligt or abgelehnt.
    #[serde(rename = "result")]
    pub ergebnis: String,
    pub am: NaiveDate,
    #[serde(default)]
    pub beleg_id: Option<Uuid>,
    /// For an Antrag auf Fristverlängerung: the day granted.
    #[serde(default)]
    pub gewaehrter_tag: Option<NaiveDate>,
}

pub struct Antwort;

impl Command for Antwort {
    const NAME: &'static str = "submission.record_answer";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::Einreichung);
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Records the answer of the authority to a filed Einreichung (bewilligt or abgelehnt) with its day and optionally the document.";
    type Payload = AntwortPayload;
    type Output = Einreichung;
    async fn handle(p: AntwortPayload, ctx: &mut Ctx) -> Result<Einreichung, Error> {
        if !["bewilligt", "abgelehnt"].contains(&p.ergebnis.as_str()) {
            return Err(validation(
                "ergebnis is bewilligt or abgelehnt",
                "Das Ergebnis ist bewilligt oder abgelehnt.",
            ));
        }
        let e = laden(ctx, p.id).await?;
        if e.eingereicht_am.is_none() {
            return Err(conflict(
                "the Einreichung is not filed yet",
                "Die Einreichung ist noch nicht eingereicht.",
                "Record the day it was filed first.",
                "erst „eingereicht am“ festhalten",
            ));
        }
        if e.antwort.is_some() {
            return Err(conflict(
                "the answer is recorded already",
                "Die Antwort ist schon festgehalten.",
                "Nothing to do.",
                "Nichts zu tun",
            ));
        }
        let h = hex::decode(&e.hash).map_err(internal)?;
        let daten =
            json!({ "ergebnis": p.ergebnis, "am": p.am, "beleg_id": p.beleg_id, "gewaehrter_tag": p.gewaehrter_tag });
        schritt(ctx, p.id, "antwort", daten, &h).await?;
        laden(ctx, p.id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "EinreichungIdPayload")]
#[serde(deny_unknown_fields)]
pub struct IdPayload {
    pub id: Uuid,
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "submission.get";
    const DESCRIPTION: &'static str = "One Einreichung with its content, hash, state and next step.";
    const KIND: Kind = Kind::Query;
    type Payload = IdPayload;
    type Output = Einreichung;
    async fn handle(p: IdPayload, ctx: &mut Ctx) -> Result<Einreichung, Error> {
        laden(ctx, p.id).await
    }
}

pub use decuma_commands::chain::Leer;

pub struct Liste;

impl Command for Liste {
    const NAME: &'static str = "submission.list";
    const DESCRIPTION: &'static str = "Every Einreichung of the Mandant, newest first, with its state.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Einreichung>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Einreichung>, Error> {
        let ids: Vec<Uuid> = sqlx::query_scalar("select id from einreichung order by erstellt_am desc, id")
            .fetch_all(ctx.db())
            .await?;
        let mut out = vec![];
        for id in ids {
            out.push(laden(ctx, id).await?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// kb verwaltung/antraege-ueber-elster.md, "Belegnachreichung": 20 attachments, 200 PDF pages
    /// and 10 MB each, 36,91 MB together; each limit itself passes, one more is refused.
    #[test]
    fn limits_of_the_attachments() {
        let w = Werte::aus(&serde_json::json!([
            { "schluessel": "anzahl", "wert": "20" },
            { "schluessel": "seiten_je_anhang", "wert": "200" },
            { "schluessel": "mb_je_anhang", "wert": "10" },
            { "schluessel": "mb_gesamt", "wert": "36.91" },
        ]));
        let mb = 1024 * 1024;
        let x = |seiten, bytes| Anhang { seiten, bytes };
        let ok = |a: &[Anhang]| anhaenge_pruefen(&w, a).is_ok();
        assert!(ok(&vec![x(Some(1), 1); 20]));
        assert!(!ok(&vec![x(Some(1), 1); 21]));
        assert!(ok(&[x(Some(200), 10 * mb)]) && ok(&[x(None, 1)]));
        assert!(!ok(&[x(Some(201), 1)]) && !ok(&[x(Some(1), 10 * mb + 1)]));
        let gesamt = 3691 * mb / 100;
        assert!(ok(&[
            x(None, 10 * mb),
            x(None, 10 * mb),
            x(None, 10 * mb),
            x(None, gesamt - 30 * mb)
        ]));
        assert!(!ok(&[
            x(None, 10 * mb),
            x(None, 10 * mb),
            x(None, 10 * mb),
            x(None, gesamt - 30 * mb + 1)
        ]));
    }
}
