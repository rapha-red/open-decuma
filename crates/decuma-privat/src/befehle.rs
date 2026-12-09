//! Commands and queries of the records and the estimate.

use decuma_commands::{Code, Command, Ctx, Error, Sprache};
use decuma_core::Uuid;
use decuma_einkommensteuer::interview::{self, Plan, Situation};
use decuma_einkommensteuer::veranlagung::{self as v, AufwandArt, Ergebnis, PflichtArt, Veranlagungsart};
use decuma_einkommensteuer::{Offen, Parameter};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::*;

const Z: Decimal = Decimal::ZERO;

// --- Erklärung ---------------------------------------------------------------------------------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstJahr")]
pub struct Jahr {
    #[serde(rename = "year")]
    pub jahr: i32,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct JahrOut {
    #[serde(rename = "year")]
    pub jahr: i32,
}

pub struct ErklaerungAnlegen;

impl Command for ErklaerungAnlegen {
    const NAME: &'static str = "tax_return.create";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Creates the Einkommensteuererklärung of the household for a Veranlagungsjahr (2025). Only a natürliche Person.";
    type Payload = Jahr;
    type Output = JahrOut;
    async fn handle(p: Jahr, ctx: &mut Ctx) -> Result<JahrOut, Error> {
        natuerlich(ctx).await?;
        jahr_angeboten(p.jahr)?;
        sqlx::query(
            "insert into est_erklaerung (mandant_id, jahr, angelegt_am) values ($1, $2, $3) on conflict (mandant_id, jahr) do nothing",
        )
        .bind(ctx.target.id())
        .bind(p.jahr)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(JahrOut { jahr: p.jahr })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EinstellenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// einzelveranlagung, zusammenveranlagung or einzelveranlagung_ehegatten; null: the statute's default.
    #[serde(default, deserialize_with = "gesetzt")]
    pub veranlagungsart: Option<Option<Veranlagungsart>>,
    /// Übereinstimmender Antrag: joint costs half each under Einzelveranlagung (§ 26a Abs. 2 Satz 2 EStG).
    #[serde(default)]
    pub haelftig: Option<bool>,
    /// The cases outside the scope answered with yes (keys of `ausserhalb_fragen`).
    #[serde(default)]
    pub ausserhalb: Option<Vec<String>>,
    /// Correction of Person A of the form (a Person id); null: the rule of the form.
    #[serde(default, deserialize_with = "gesetzt")]
    pub person_a: Option<Option<Uuid>>,
    /// Under Einzelveranlagung of spouses: Person A's share (0 to 1) of the § 35a ceilings, when
    /// both notify another split than half each; null: half each.
    #[serde(default, deserialize_with = "gesetzt")]
    pub aufteilung_35a_a: Option<Option<Decimal>>,
}

/// A field that may be absent (unchanged) or null (reset): null is `Some(None)`, not `None`.
fn gesetzt<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Eingestellt {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub veranlagungsart: Option<Veranlagungsart>,
    pub haelftig: bool,
    pub ausserhalb: Vec<String>,
}

pub struct ErklaerungEinstellen;

impl Command for ErklaerungEinstellen {
    const NAME: &'static str = "tax_return.configure";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Records the household's choices: the Veranlagungsart (changeable until the Freigabe), the Antrag on halving joint costs, and the answers to the cases outside the scope.";
    type Payload = EinstellenPayload;
    type Output = Eingestellt;
    async fn handle(p: EinstellenPayload, ctx: &mut Ctx) -> Result<Eingestellt, Error> {
        natuerlich(ctx).await?;
        erklaerung_da(ctx, p.jahr).await?;
        let g = laden(ctx, p.jahr).await?;
        let art = p.veranlagungsart.unwrap_or(g.veranlagungsart);
        if art == Some(Veranlagungsart::Zusammenveranlagung) && !v::zusammen_moeglich(&g.haushalt) {
            let (en, de) = if g.haushalt.personen.len() != 2 {
                (
                    "the Zusammenveranlagung needs two Personen",
                    "Die Zusammenveranlagung setzt zwei Personen voraus.",
                )
            } else if g.haushalt.ehe.is_none() {
                (
                    "the Zusammenveranlagung needs the marriage (Konto > Haushalt)",
                    "Die Zusammenveranlagung setzt eine Ehe voraus; trage das Datum der Heirat ein.",
                )
            } else {
                (
                    "the spouses lived permanently apart for the whole year (§ 26 Abs. 1 EStG)",
                    "Die Ehegatten lebten das ganze Jahr dauernd getrennt (§ 26 Abs. 1 EStG).",
                )
            };
            return Err(validation(en, de));
        }
        if art == Some(Veranlagungsart::EinzelveranlagungEhegatten) && g.haushalt.personen.len() != 2 {
            return Err(validation(
                "the Einzelveranlagung of spouses needs two Personen",
                "Die Einzelveranlagung von Ehegatten setzt zwei Personen voraus.",
            ));
        }
        let ausserhalb = p.ausserhalb.unwrap_or(g.haushalt.ausserhalb.clone());
        if let Some(k) = ausserhalb.iter().find(|k| !v::AUSSERHALB.iter().any(|(a, _)| a == k)) {
            return Err(validation(format!("unknown case {k}"), format!("Unbekannter Fall {k}")));
        }
        let haelftig = p.haelftig.unwrap_or(g.haelftig);
        if let Some(Some(a)) = p.person_a
            && !g.personen.iter().any(|x| x.id == a)
        {
            return Err(validation(
                "person_a: no Person of this Mandant",
                "person_a: keine erfasste Person",
            ));
        }
        if let Some(a) = p.aufteilung_35a_a {
            if a.is_some_and(|x| x < Z || x > Decimal::ONE) {
                return Err(validation(
                    "aufteilung_35a_a: between 0 and 1",
                    "aufteilung_35a_a: zwischen 0 und 1",
                ));
            }
            sqlx::query("update est_erklaerung set aufteilung_35a_a = $2 where jahr = $1")
                .bind(p.jahr)
                .bind(a)
                .execute(ctx.db())
                .await?;
        }
        if let Some(a) = p.person_a {
            sqlx::query("update est_erklaerung set person_a = $2 where jahr = $1")
                .bind(p.jahr)
                .bind(a)
                .execute(ctx.db())
                .await?;
        }
        let art_text = art.map(|a| {
            serde_json::to_value(a)
                .unwrap_or_default()
                .as_str()
                .unwrap_or_default()
                .to_string()
        });
        sqlx::query("update est_erklaerung set veranlagungsart = $2, haelftig = $3, ausserhalb = $4 where jahr = $1")
            .bind(p.jahr)
            .bind(art_text)
            .bind(haelftig)
            .bind(&ausserhalb)
            .execute(ctx.db())
            .await?;
        Ok(Eingestellt {
            jahr: p.jahr,
            veranlagungsart: art,
            haelftig,
            ausserhalb,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AbschnittPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub abschnitt: String,
    #[serde(rename = "done")]
    pub erledigt: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AbschnittOut {
    pub abschnitt: String,
    #[serde(rename = "done")]
    pub erledigt: bool,
}

pub struct Abschnitt;

impl Command for Abschnitt {
    const NAME: &'static str = "tax_return.set_section";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Marks a section of the interview as done, or reopens it.";
    type Payload = AbschnittPayload;
    type Output = AbschnittOut;
    async fn handle(p: AbschnittPayload, ctx: &mut Ctx) -> Result<AbschnittOut, Error> {
        natuerlich(ctx).await?;
        erklaerung_da(ctx, p.jahr).await?;
        if !v::ABSCHNITTE.contains(&p.abschnitt.as_str()) {
            return Err(validation(
                format!(
                    "unknown section {}; sections: {}",
                    p.abschnitt,
                    v::ABSCHNITTE.join(", ")
                ),
                format!(
                    "Unbekannter Abschnitt {}; Abschnitte: {}",
                    p.abschnitt,
                    v::ABSCHNITTE.join(", ")
                ),
            ));
        }
        let sql = if p.erledigt {
            "update est_erklaerung set erledigt = array_append(array_remove(erledigt, $2), $2) where jahr = $1"
        } else {
            "update est_erklaerung set erledigt = array_remove(erledigt, $2) where jahr = $1"
        };
        sqlx::query(sql)
            .bind(p.jahr)
            .bind(&p.abschnitt)
            .execute(ctx.db())
            .await?;
        Ok(AbschnittOut {
            abschnitt: p.abschnitt,
            erledigt: p.erledigt,
        })
    }
}

// --- Master records ----------------------------------------------------------------------------

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StammPayload {
    /// The record to replace; absent: a new one.
    #[serde(default)]
    pub id: Option<Uuid>,
    /// person, ehe, kind, mietobjekt, rente, betrieb.
    #[serde(rename = "kind")]
    pub art: String,
    /// The Person (person, rente) or the Betrieb (betrieb) it belongs to.
    #[serde(default)]
    pub bezug: Option<Uuid>,
    pub werte: Value,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstIdOut")]
pub struct IdOut {
    pub id: Uuid,
}

async fn bezug_pruefen(ctx: &mut Ctx, tabelle: &str, id: Option<Uuid>, was: &str, was_de: &str) -> Result<(), Error> {
    let Some(id) = id else {
        return Err(validation(
            format!("bezug: the {was} is missing"),
            format!("bezug: {was_de} fehlt"),
        ));
    };
    let sql = if tabelle == "person" {
        "select exists(select 1 from person where id = $1)"
    } else {
        "select exists(select 1 from betrieb where id = $1)"
    };
    let da: bool = sqlx::query_scalar(sql).bind(id).fetch_one(ctx.db()).await?;
    if !da {
        return Err(validation(
            format!("bezug: the {was} is not part of this Mandant"),
            format!("bezug: {was_de} gehört nicht dazu"),
        ));
    }
    Ok(())
}

pub struct StammSetzen;

impl Command for StammSetzen {
    const NAME: &'static str = "private.set_master_record";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Creates or replaces a master record of the Privatsphäre that lives across years: the tax data of a Person, the marriage, a Kind, a Mietobjekt, a Rente (with the steuerfreier Teil fixed once), the Einkunftsart of a Betrieb.";
    type Payload = StammPayload;
    type Output = IdOut;
    async fn handle(p: StammPayload, ctx: &mut Ctx) -> Result<IdOut, Error> {
        natuerlich(ctx).await?;
        stamm_pruefen(&p.art, &p.werte)?;
        match p.art.as_str() {
            "person" | "rente" => bezug_pruefen(ctx, "person", p.bezug, "Person", "die Person").await?,
            "betrieb" => bezug_pruefen(ctx, "betrieb", p.bezug, "Betrieb", "der Betrieb").await?,
            _ => {}
        }
        // One record per Person and per Betrieb, one marriage.
        let vorhanden: Option<Uuid> = match p.art.as_str() {
            "person" | "betrieb" => {
                sqlx::query_scalar("select id from est_stamm where art = $1 and bezug = $2")
                    .bind(&p.art)
                    .bind(p.bezug)
                    .fetch_optional(ctx.db())
                    .await?
            }
            "ehe" => {
                sqlx::query_scalar("select id from est_stamm where art = 'ehe'")
                    .fetch_optional(ctx.db())
                    .await?
            }
            _ => None,
        };
        let id = p.id.or(vorhanden).unwrap_or_else(Uuid::new_v4);
        if let Some(alt) = p.id {
            let art: Option<String> = sqlx::query_scalar("select art from est_stamm where id = $1")
                .bind(alt)
                .fetch_optional(ctx.db())
                .await?;
            if art.is_some_and(|a| a != p.art) {
                return Err(validation(
                    "id names a record of another kind",
                    "Die id gehört zu einem Satz anderer Art.",
                ));
            }
        }
        sqlx::query(
            "insert into est_stamm (mandant_id, id, art, bezug, werte, geaendert_am) values ($1, $2, $3, $4, $5, $6)
             on conflict (id) do update set bezug = excluded.bezug, werte = excluded.werte, geaendert_am = excluded.geaendert_am",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&p.art)
        .bind(p.bezug)
        .bind(&p.werte)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(IdOut { id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstIdPayload")]
pub struct IdPayload {
    pub id: Uuid,
}

pub struct StammEntfernen;

impl Command for StammEntfernen {
    const NAME: &'static str = "private.remove_master_record";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str =
        "Removes a master record (for example a Kind) and the Angaben of every year that belong to it.";
    type Payload = IdPayload;
    type Output = IdOut;
    async fn handle(p: IdPayload, ctx: &mut Ctx) -> Result<IdOut, Error> {
        natuerlich(ctx).await?;
        sqlx::query("delete from est_angabe where bezug = $1")
            .bind(p.id)
            .execute(ctx.db())
            .await?;
        let n = sqlx::query("delete from est_stamm where id = $1")
            .bind(p.id)
            .execute(ctx.db())
            .await?;
        if n.rows_affected() == 0 {
            return Err(Error::new(Code::NotFound, "no such record").de("Diesen Satz gibt es nicht."));
        }
        Ok(IdOut { id: p.id })
    }
}

// --- Angaben -----------------------------------------------------------------------------------

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "PrivatAngabePayload")]
#[serde(deny_unknown_fields)]
pub struct AngabePayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// The Angabe to replace; absent: a new one.
    #[serde(default)]
    pub id: Option<Uuid>,
    /// lohnsteuerbescheinigung, arbeit, vorsorge, aufwand, mietobjekt_jahr, rente_jahr, gewinn,
    /// steuerbescheinigung, foreign_capital_income, kapitalvermoegen (Anlage KAP), own_entry (a line
    /// of a topic not computed, `result.not_computed`), situation (the household's situation of
    /// `tax_return.questions`, one per year, no bezug).
    #[serde(rename = "kind")]
    pub art: String,
    /// The Person (lohnsteuerbescheinigung, arbeit, vorsorge, the Anlage KAP kinds, own_entry), the master record (mietobjekt_jahr,
    /// rente_jahr) or the Betrieb (gewinn).
    #[serde(default)]
    pub bezug: Option<Uuid>,
    pub werte: Value,
    /// getippt (default), beleg, hinweis, api.
    #[serde(default)]
    #[serde(rename = "origin")]
    pub herkunft: Option<String>,
    #[serde(default)]
    pub beleg_ids: Vec<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AngabeOut {
    pub id: Uuid,
}

pub struct AngabeSetzen;

/// Writes an Angabe and returns its id; checks belong to the caller.
pub(crate) async fn angabe_schreiben(ctx: &mut Ctx, p: &AngabePayload, herkunft: &str) -> Result<Uuid, Error> {
    natuerlich(ctx).await?;
    erklaerung_da(ctx, p.jahr).await?;
    angabe_pruefen(&p.art, p.jahr, &p.werte)?;
    match p.art.as_str() {
        "lohnsteuerbescheinigung"
        | "arbeit"
        | "vorsorge"
        | "steuerbescheinigung"
        | "foreign_capital_income"
        | "kapitalvermoegen" => bezug_pruefen(ctx, "person", p.bezug, "Person", "die Person").await?,
        "situation" if p.bezug.is_some() => {
            return Err(validation(
                "bezug: the situation belongs to the household, without bezug",
                "bezug: Die Lage gehört zum Haushalt, ohne bezug.",
            ));
        }
        "own_entry" => {
            bezug_pruefen(ctx, "person", p.bezug, "Person", "die Person").await?;
            let o: crate::OwnEntryAngabe = serde_json::from_value(p.werte.clone()).map_err(internal)?;
            let (n, _) = v::entry_line(&o.form, &o.line).ok_or_else(|| internal("entry line"))?;
            if !v::topic_not_computed(&laden(ctx, p.jahr).await?.haushalt, n.topic) {
                return Err(validation(
                    format!(
                        "line: {} line {} belongs to the case {}, which is not answered with yes (tax_return.configure, ausserhalb)",
                        o.form, o.line, n.topic
                    ),
                    format!(
                        "line: {} Zeile {} gehört zum Fall {}, der nicht mit Ja beantwortet ist.",
                        o.form, o.line, n.topic
                    ),
                ));
            }
        }
        "mietobjekt_jahr" | "rente_jahr" => {
            let art = if p.art == "mietobjekt_jahr" {
                "mietobjekt"
            } else {
                "rente"
            };
            let stamm: Option<Value> = sqlx::query_scalar("select werte from est_stamm where id = $1 and art = $2")
                .bind(p.bezug)
                .bind(art)
                .fetch_optional(ctx.db())
                .await?;
            let Some(stamm) = stamm else {
                return Err(validation(
                    format!("bezug: no {art} of this Mandant"),
                    format!("bezug: kein Satz {art} hier"),
                ));
            };
            if art == "rente"
                && let Ok(r) = serde_json::from_value::<RenteStamm>(stamm)
                && chrono::Datelike::year(&r.beginn) > p.jahr
            {
                return Err(validation(
                    format!(
                        "beginn: the Rente starts after {}; it belongs to a later Erklärung",
                        p.jahr
                    ),
                    format!(
                        "beginn: Die Rente beginnt nach {}; sie gehört in eine spätere Erklärung.",
                        p.jahr
                    ),
                ));
            }
        }
        "gewinn" => {
            bezug_pruefen(ctx, "betrieb", p.bezug, "Betrieb", "der Betrieb").await?;
            let gebucht: bool = sqlx::query_scalar("select exists(select 1 from buchung where betrieb_id = $1)")
                .bind(p.bezug)
                .fetch_one(ctx.db())
                .await?;
            let gw: Gewinn = serde_json::from_value(p.werte.clone()).map_err(internal)?;
            let min = parameter(ctx, p.jahr)
                .await?
                .d("gewerbe", "mindesthebesatz")
                .map_err(internal)?;
            if gw.hebesatz.is_some_and(|h| h < min) {
                return Err(validation(
                    format!("hebesatz: below the Mindesthebesatz of {min} percent"),
                    format!("hebesatz: unter dem Mindesthebesatz von {min} Prozent"),
                ));
            }
            if gebucht {
                return Err(Error::new(
                    Code::Conflict,
                    "this Betrieb keeps its books in the product; its profit comes from its Gewinnermittlung",
                )
                .de("Dieser Betrieb führt seine Bücher hier; der Gewinn kommt aus seiner Gewinnermittlung.")
                .next("Change the profit in the Gewinnermittlung of the Betrieb.")
                .next_de("Gewinn in der Gewinnermittlung des Betriebs ändern"));
            }
        }
        "aufwand" => {
            let a: AufwandAngabe = serde_json::from_value(p.werte.clone()).map_err(internal)?;
            if let Some(k) = a.kind {
                let da: bool =
                    sqlx::query_scalar("select exists(select 1 from est_stamm where id = $1 and art = 'kind')")
                        .bind(k)
                        .fetch_one(ctx.db())
                        .await?;
                if !da {
                    return Err(validation(
                        "kind: no Kind of this Mandant",
                        "kind: kein Kind dieses Mandanten",
                    ));
                }
            }
        }
        _ => {}
    }
    // elster: written only by prefill.adopt, from a value fetched from the tax administration.
    if !["getippt", "beleg", "hinweis", "api", "elster"].contains(&herkunft) {
        return Err(validation(
            "herkunft is getippt, beleg, hinweis or api",
            "herkunft ist getippt, beleg, hinweis oder api",
        ));
    }
    // One situation per year: a new one replaces the stored one.
    let bisher: Option<Uuid> = if p.art == "situation" && p.id.is_none() {
        sqlx::query_scalar("select id from est_angabe where jahr = $1 and art = 'situation'")
            .bind(p.jahr)
            .fetch_optional(ctx.db())
            .await?
    } else {
        None
    };
    let id = p.id.or(bisher).unwrap_or_else(Uuid::new_v4);
    sqlx::query(
        "insert into est_angabe (mandant_id, id, jahr, art, bezug, werte, herkunft, beleg_ids, geaendert_am)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         on conflict (id) do update set art = excluded.art, bezug = excluded.bezug, werte = excluded.werte,
           herkunft = excluded.herkunft, beleg_ids = excluded.beleg_ids, geaendert_am = excluded.geaendert_am",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(p.jahr)
    .bind(&p.art)
    .bind(p.bezug)
    .bind(&p.werte)
    .bind(herkunft)
    .bind(&p.beleg_ids)
    .bind(ctx.now)
    .execute(ctx.db())
    .await?;
    Ok(id)
}

impl Command for AngabeSetzen {
    const NAME: &'static str = "input.set";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Creates or replaces an Angabe of the Veranlagungsjahr (a Lohnsteuerbescheinigung, the way to work and Werbungskosten, Vorsorge, a cost of the household, the year of a Mietobjekt or a Rente, the profit of a Betrieb without books). Returns warnings when the entry has no effect, makes the Erklärung a Pflicht, or touches a point that depends on the facts of the case.";
    type Payload = AngabePayload;
    type Output = AngabeOut;
    async fn handle(p: AngabePayload, ctx: &mut Ctx) -> Result<AngabeOut, Error> {
        let vorher = berechnen(ctx, p.jahr).await.ok().map(|x| x.1);
        let herkunft = p.herkunft.clone().unwrap_or_else(|| "getippt".into());
        if herkunft == "elster" {
            return Err(validation(
                "herkunft is getippt, beleg, hinweis or api",
                "herkunft ist getippt, beleg, hinweis oder api",
            ));
        }
        let id = angabe_schreiben(ctx, &p, &herkunft).await?;
        if p.art == "rente_jahr" {
            steuerfreien_teil_festschreiben(ctx, &p).await?;
        }
        let (g, nachher, par) = berechnen(ctx, p.jahr).await?;
        warnungen(ctx, &p, &g, vorher.as_ref(), &nachher, &par).await?;
        Ok(AngabeOut { id })
    }
}

/// In the year after the start of a Basisrente the steuerfreier Teil is fixed for the whole term
/// (§ 22 Nr. 1 Satz 3 Buchst. a Doppelbuchst. aa Satz 5 EStG): stored on the master record, read by
/// every later year.
async fn steuerfreien_teil_festschreiben(ctx: &mut Ctx, p: &AngabePayload) -> Result<(), Error> {
    let werte: Option<Value> = sqlx::query_scalar("select werte from est_stamm where id = $1 and art = 'rente'")
        .bind(p.bezug)
        .fetch_optional(ctx.db())
        .await?;
    let Some(werte) = werte else { return Ok(()) };
    let r: RenteStamm = serde_json::from_value(werte).map_err(internal)?;
    if r.art != RentenArt::Basis || r.steuerfreier_teil.is_some() || chrono::Datelike::year(&r.beginn) + 1 != p.jahr {
        return Ok(());
    }
    let j: RenteJahr = serde_json::from_value(p.werte.clone()).map_err(internal)?;
    let par = parameter(ctx, p.jahr).await?;
    let b = decuma_einkommensteuer::anlagen::Basisrente {
        beginn: r.beginn,
        jahresbetrag: j.jahresbetrag,
        ..Default::default()
    };
    if let Ok(Ok(e)) = decuma_einkommensteuer::anlagen::basisrente(&par, p.jahr, &b)
        && let Some(f) = e.steuerfreier_teil
    {
        sqlx::query(
            "update est_stamm set werte = jsonb_set(werte, '{steuerfreier_teil}', to_jsonb($2::text)) where id = $1",
        )
        .bind(p.bezug)
        .bind(f.to_string())
        .execute(ctx.db())
        .await?;
    }
    Ok(())
}

/// The warnings of `input.set`, from the engine before and after the change.
async fn warnungen(
    ctx: &mut Ctx,
    p: &AngabePayload,
    g: &Geladen,
    vorher: Option<&Ergebnis>,
    e: &Ergebnis,
    par: &Parameter,
) -> Result<(), Error> {
    let person = p.bezug.and_then(|b| g.personen.iter().position(|x| x.id == b));
    let rechnung = e.gewaehlte().or(e.einzeln.first());
    let rechnung_von = |i: usize| e.gewaehlte().filter(|r| r.personen.contains(&i)).or(e.einzeln.get(i));
    if p.art == "arbeit"
        && let Some(i) = person
        && let Some(r) = rechnung_von(i)
        && let Some(ek) = r
            .personen
            .iter()
            .position(|x| *x == i)
            .and_then(|k| r.einkuenfte.get(k))
    {
        let pb = par.d("arbeitnehmer", "pauschbetrag").map_err(internal)?;
        let h = &g.haushalt.personen[i];
        let nachgewiesen = ek.werbungskosten_n;
        if nachgewiesen == pb.min(h.lohn.iter().map(|l| l.bruttoarbeitslohn).sum()) {
            let eigene = eigene_werbungskosten(par, h).map_err(internal)?;
            if eigene < pb {
                let fehlt = pb - eigene;
                ctx.warn(
                    "no_effect",
                    &format!(
                        "Your Werbungskosten of {} are below the Arbeitnehmer-Pauschbetrag of {}; a further entry counts only above {} more (§ 9a EStG).",
                        eur(eigene, Sprache::En),
                        eur(pb, Sprache::En),
                        eur(fehlt, Sprache::En)
                    ),
                    &format!(
                        "Deine Werbungskosten von {} liegen unter dem Arbeitnehmer-Pauschbetrag von {}; eine weitere Eingabe wirkt sich erst aus, wenn noch {} dazukommen (§ 9a EStG).",
                        eur(eigene, Sprache::De),
                        eur(pb, Sprache::De),
                        eur(fehlt, Sprache::De)
                    ),
                );
            }
        }
    }
    if p.art == "aufwand" {
        let a: AufwandAngabe = serde_json::from_value(p.werte.clone()).map_err(internal)?;
        if !a.ueberweisung
            && matches!(
                a.art,
                AufwandArt::Kinderbetreuung | AufwandArt::Handwerker | AufwandArt::HaushaltsnaheDienstleistung
            )
        {
            ctx.warn(
                "payment_method_not_eligible",
                "Paid in cash: this cost counts only with an invoice and a payment to the provider's account (§ 10 Abs. 1 Nr. 5, § 35a Abs. 5 EStG); it has no effect.",
                "Bar bezahlt: diese Kosten zählen nur mit Rechnung und Zahlung auf das Konto des Leistenden (§ 10 Abs. 1 Nr. 5, § 35a Abs. 5 EStG); sie wirken sich nicht aus.",
            );
        }
        if let Some(r) = rechnung {
            if a.art == AufwandArt::SonstigeVorsorge && r.sonderausgaben.sonstige_vorsorge_wirkung == Z {
                ctx.warn(
                    "no_effect",
                    "Further insurance contributions have no effect: the basic health and care contributions already exceed the maximum (§ 10 Abs. 4 Satz 4 EStG).",
                    "Weitere Versicherungsbeiträge wirken sich nicht aus, weil die Basisbeiträge den Höchstbetrag bereits übersteigen (§ 10 Abs. 4 Satz 4 EStG).",
                );
            }
            if a.art == AufwandArt::Krankheitskosten && r.aussergewoehnliche_belastungen == Z {
                ctx.warn(
                    "no_effect",
                    &format!(
                        "Medical costs count only above {} (§ 33 Abs. 3 EStG).",
                        eur(r.zumutbare_belastung, Sprache::En)
                    ),
                    &format!(
                        "Krankheitskosten wirken sich erst oberhalb von {} aus (§ 33 Abs. 3 EStG).",
                        eur(r.zumutbare_belastung, Sprache::De)
                    ),
                );
            }
        }
    }
    if e.pflicht.art == PflichtArt::Pflicht && vorher.is_none_or(|x| x.pflicht.art != PflichtArt::Pflicht) {
        ctx.warn(
            "pflichtveranlagung",
            &format!(
                "With this entry the Erklärung is mandatory ({}); it is due on {}.",
                e.pflicht.fall,
                datum_opt(e.pflicht.frist, Sprache::En)
            ),
            &format!(
                "Mit dieser Angabe ist die Erklärung Pflicht ({}); sie ist bis {} abzugeben.",
                e.pflicht.fall,
                datum_opt(e.pflicht.frist, Sprache::De)
            ),
        );
    }
    let neu: Vec<&Offen> = e
        .offen
        .iter()
        .filter(|o| vorher.is_none_or(|x| !x.offen.contains(o)))
        .collect();
    for o in neu {
        let code = match o.code {
            "steuerfreier_teil_ersatzweise" => "steuerfreier_teil_ersatzweise",
            _ if o.sperrt() => "fachlich_zu_beurteilen",
            _ => continue,
        };
        ctx.warn(code, o.text_en, o.text);
    }
    if p.art == "gewinn" && e.betriebe.iter().any(|b| b.gewerbesteuer.is_some() && !b.aus_bescheid) {
        ctx.warn(
            "gewerbesteuer_from_hebesatz",
            "The Gewerbesteuer is computed from the profit and the Hebesatz; enter Messbetrag and Gewerbesteuer from the notices once you have them.",
            "Die Gewerbesteuer ist aus Gewinn und Hebesatz berechnet; trage Messbetrag und Gewerbesteuer aus den Bescheiden ein, sobald sie vorliegen.",
        );
    }
    if p.art == "mietobjekt_jahr" {
        for va in &e.anlagen_v {
            let a = &va.anschaffungsnah;
            let ende = chrono::NaiveDate::from_ymd_opt(g.jahr, 12, 31).unwrap_or(a.zeitraum_bis);
            if !a.ueberschritten && a.summe_im_zeitraum > Z && a.zeitraum_bis >= ende - chrono::Days::new(365) {
                ctx.warn(
                    "limit_almost_reached",
                    &format!(
                        "Repairs since the purchase: {} net. From {} until {} they would count only through the depreciation (§ 6 Abs. 1 Nr. 1a EStG).",
                        eur(a.summe_im_zeitraum, Sprache::En),
                        eur(a.grenze, Sprache::En),
                        datum_text(a.zeitraum_bis, Sprache::En)
                    ),
                    &format!(
                        "Instandsetzungen seit dem Kauf: {} ohne Umsatzsteuer. Ab {} bis zum {} wären sie nur über die Abschreibung abziehbar (§ 6 Abs. 1 Nr. 1a EStG).",
                        eur(a.summe_im_zeitraum, Sprache::De),
                        eur(a.grenze, Sprache::De),
                        datum_text(a.zeitraum_bis, Sprache::De)
                    ),
                );
            }
        }
    }
    let abgegeben: bool = sqlx::query_scalar("select exists(select 1 from uebermittelt where meldung like $1)")
        .bind(format!("est-{}%", g.jahr))
        .fetch_one(ctx.db())
        .await?;
    if abgegeben {
        ctx.warn(
            "tax_return_already_filed",
            "The Erklärung was already filed; the Meldung shows the filed and the new value side by side.",
            "Die Erklärung ist schon abgegeben; die Meldung zeigt den abgegebenen und den neuen Wert nebeneinander.",
        );
    }
    Ok(())
}

/// The Werbungskosten a Person proved, before the comparison with the Pauschbetrag.
fn eigene_werbungskosten(p: &Parameter, h: &v::Person) -> Result<Decimal, decuma_einkommensteuer::Fehlt> {
    use decuma_einkommensteuer::abzuege as ab;
    let wege = match &h.wege {
        Some(w) => ab::entfernungspauschale(p, w.entfernung_km, w.arbeitstage, w.kraftwagen)?,
        None => Z,
    };
    Ok(wege
        + ab::tagespauschale(p, h.tage_zu_hause)?
        + h.arbeitsmittel
        + h.fortbildung
        + h.kontofuehrung
        + h.weitere_werbungskosten
        + h.union_dues)
}

pub struct AngabeEntfernen;

impl Command for AngabeEntfernen {
    const NAME: &'static str = "input.remove";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Removes an Angabe; the Command-Log keeps its old value.";
    type Payload = IdPayload;
    type Output = IdOut;
    async fn handle(p: IdPayload, ctx: &mut Ctx) -> Result<IdOut, Error> {
        natuerlich(ctx).await?;
        let n = sqlx::query("delete from est_angabe where id = $1")
            .bind(p.id)
            .execute(ctx.db())
            .await?;
        if n.rows_affected() == 0 {
            return Err(Error::new(Code::NotFound, "no such Angabe").de("Diese Angabe gibt es nicht."));
        }
        Ok(IdOut { id: p.id })
    }
}

// --- Hinweise ----------------------------------------------------------------------------------

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstVorschlag")]
pub struct Vorschlag {
    #[serde(rename = "kind")]
    pub art: String,
    #[serde(default)]
    pub bezug: Option<Uuid>,
    pub werte: Value,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HinweisPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    #[serde(rename = "title")]
    pub titel: String,
    pub norm: String,
    #[serde(rename = "proposal")]
    pub vorschlag: Vorschlag,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct HinweisOut {
    pub id: Uuid,
    /// Outcome with the proposal minus without (positive: more refund), computed by the engine.
    pub wirkung: Decimal,
}

/// Outcome of the household with the proposed Angabe added minus without, computed in memory.
async fn wirkung_vorschlag(ctx: &mut Ctx, jahr: i32, v: &Vorschlag) -> Result<Decimal, Error> {
    mit_ohne(ctx, jahr, v).await.map(|(mit, ohne)| mit - ohne)
}

/// The outcome with the proposed Angabe added and the outcome without it (Erstattung positive).
async fn mit_ohne(ctx: &mut Ctx, jahr: i32, v: &Vorschlag) -> Result<(Decimal, Decimal), Error> {
    angabe_pruefen(&v.art, jahr, &v.werte)?;
    let (_, ohne, p) = berechnen(ctx, jahr).await?;
    let dazu = crate::AngabeInfo {
        id: Uuid::new_v4(),
        art: v.art.clone(),
        bezug: v.bezug,
        werte: v.werte.clone(),
        herkunft: "hinweis".into(),
        beleg_ids: vec![],
    };
    let g = crate::laden_mit(ctx, jahr, Some(dazu)).await?;
    let mit = v::veranlagen(&p, &g.haushalt).map_err(internal)?;
    Ok((v::ausgang(&mit), v::ausgang(&ohne)))
}

pub struct HinweisErfassen;

impl Command for HinweisErfassen {
    const NAME: &'static str = "notice.record";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Records a Hinweis of the user's own agent with a proposed Angabe; its effect in euro is computed by the engine (result with the proposal minus without).";
    type Payload = HinweisPayload;
    type Output = HinweisOut;
    async fn handle(p: HinweisPayload, ctx: &mut Ctx) -> Result<HinweisOut, Error> {
        natuerlich(ctx).await?;
        erklaerung_da(ctx, p.jahr).await?;
        let quelle = if matches!(ctx.actor, decuma_commands::Actor::System { .. }) {
            "port"
        } else {
            "api"
        };
        hinweis_speichern(ctx, p.jahr, quelle, &p.titel, &p.norm, &p.vorschlag, None).await
    }
}

/// Stores a Hinweis with its proposal; the effect is the engine's.
async fn hinweis_speichern(
    ctx: &mut Ctx,
    jahr: i32,
    quelle: &str,
    titel: &str,
    norm: &str,
    vorschlag: &Vorschlag,
    beleg_id: Option<Uuid>,
) -> Result<HinweisOut, Error> {
    let wirkung = wirkung_vorschlag(ctx, jahr, vorschlag).await?;
    let id = Uuid::new_v4();
    sqlx::query(
        "insert into est_hinweis (mandant_id, id, jahr, quelle, titel, norm, vorschlag, zustand, erstellt_am, beleg_id)
         values ($1, $2, $3, $4, $5, $6, $7, 'offen', $8, $9)",
    )
    .bind(ctx.target.id())
    .bind(id)
    .bind(jahr)
    .bind(quelle)
    .bind(titel)
    .bind(norm)
    .bind(sqlx::types::Json(vorschlag))
    .bind(ctx.now)
    .bind(beleg_id)
    .execute(ctx.db())
    .await?;
    Ok(HinweisOut { id, wirkung })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AusBelegPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub beleg_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AusBelegOut {
    #[serde(rename = "notices")]
    pub hinweise: Vec<HinweisOut>,
}

pub struct HinweisAusBeleg;

impl Command for HinweisAusBeleg {
    const NAME: &'static str = "notice.create_from_beleg";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Has the installation's Hinweis provider (port HinweisQuelle) read one Beleg of the household and records the Hinweise it proposes, each with its effect in euro computed by the engine. Without a provider it is refused; rule-computed Hinweise need none.";
    type Payload = AusBelegPayload;
    type Output = AusBelegOut;
    async fn handle(p: AusBelegPayload, ctx: &mut Ctx) -> Result<AusBelegOut, Error> {
        natuerlich(ctx).await?;
        erklaerung_da(ctx, p.jahr).await?;
        let Ok(quelle) = ctx.services.get::<decuma_ports::Hinweisquelle>() else {
            return Err(Error::new(
                Code::NotAllowed,
                "this installation has no Hinweis provider; rule Hinweise come without one",
            )
            .de("Diese Installation liest keine Belege für Hinweise.")
            .next(
                "Enter the values of the Beleg in the interview; the Hinweise from your entries appear by themselves.",
            )
            .next_de(
                "Trag die Werte des Belegs im Interview ein; die Hinweise aus deinen Angaben erscheinen von selbst.",
            ));
        };
        let seiten: Option<Vec<Vec<u8>>> = sqlx::query_scalar("select seiten from beleg where id = $1")
            .bind(p.beleg_id)
            .fetch_optional(ctx.db())
            .await?;
        let Some(seiten) = seiten else {
            return Err(Error::new(Code::NotFound, "no such Beleg").de("Diesen Beleg gibt es nicht."));
        };
        let ablage = ctx.services.get::<decuma_belege::Ablage>()?;
        let decuma_commands::Target::Mandant(m) = ctx.target else {
            return Err(internal("a Beleg belongs to a Mandant"));
        };
        let mut s = vec![];
        for h in &seiten {
            let hash: [u8; 32] = h.as_slice().try_into().map_err(internal)?;
            let (d, inhalt) = ablage.lesen(ctx.db(), m, &hash).await?;
            s.push(decuma_ports::Seite {
                hash: hex::encode(h),
                stored_hash: hex::encode(h),
                medientyp: d.medientyp,
                inhalt,
            });
        }
        let angaben: Value = sqlx::query_scalar(
            "select coalesce(jsonb_agg(jsonb_build_object('id', id, 'art', art, 'bezug', bezug, 'werte', werte)), '[]')
             from est_angabe where jahr = $1",
        )
        .bind(p.jahr)
        .fetch_one(ctx.db())
        .await?;
        // ponytail: the provider is asked inside the Command's transaction, as the OCR port is.
        let vorschlaege = quelle.0.hinweise(p.jahr, &angaben, &s).await.map_err(|grund| {
            Error::new(
                Code::Conflict,
                format!("the Beleg could not be read for Hinweise: {grund}"),
            )
            .de(format!("Der Beleg konnte für Hinweise nicht gelesen werden: {grund}"))
            .next("Enter the values of the Beleg in the interview.")
            .next_de("Trag die Werte des Belegs im Interview ein")
        })?;
        let mut hinweise = vec![];
        for h in vorschlaege {
            let v: Vorschlag = serde_json::from_value(h.vorschlag)
                .map_err(|e| internal(format!("the Hinweis provider proposed an Angabe of another shape: {e}")))?;
            hinweise.push(hinweis_speichern(ctx, p.jahr, "port", &h.titel, &h.norm, &v, Some(p.beleg_id)).await?);
        }
        Ok(AusBelegOut { hinweise })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "PrivatUebernommen")]
pub struct Uebernommen {
    pub angabe_id: Uuid,
}

pub struct HinweisUebernehmen;

impl Command for HinweisUebernehmen {
    const NAME: &'static str = "notice.adopt";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Takes over a Hinweis: writes its proposed Angabe with the origin hinweis.";
    type Payload = IdPayload;
    type Output = Uebernommen;
    async fn handle(p: IdPayload, ctx: &mut Ctx) -> Result<Uebernommen, Error> {
        natuerlich(ctx).await?;
        let h: Option<(i32, sqlx::types::Json<Vorschlag>, String)> =
            sqlx::query_as("select jahr, vorschlag, zustand from est_hinweis where id = $1")
                .bind(p.id)
                .fetch_optional(ctx.db())
                .await?;
        let Some((jahr, vorschlag, zustand)) = h else {
            return Err(Error::new(Code::NotFound, "no such Hinweis").de("Diesen Hinweis gibt es nicht."));
        };
        if zustand == "uebernommen" {
            return Err(Error::new(Code::Conflict, "the Hinweis was already taken over")
                .de("Der Hinweis ist schon übernommen."));
        }
        let a = AngabePayload {
            jahr,
            id: None,
            art: vorschlag.0.art.clone(),
            bezug: vorschlag.0.bezug,
            werte: vorschlag.0.werte.clone(),
            herkunft: None,
            beleg_ids: vec![],
        };
        let angabe_id = angabe_schreiben(ctx, &a, "hinweis").await?;
        sqlx::query("update est_hinweis set zustand = 'uebernommen' where id = $1")
            .bind(p.id)
            .execute(ctx.db())
            .await?;
        Ok(Uebernommen { angabe_id })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BeiseitePayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// A stored Hinweis, or `code` for a rule Hinweis.
    #[serde(default)]
    pub id: Option<Uuid>,
    #[serde(default)]
    pub code: Option<String>,
    /// true: take "Nicht relevant" back.
    #[serde(default)]
    #[serde(rename = "back")]
    pub zurueck: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstZustand")]
pub struct Zustand {
    #[serde(rename = "state")]
    pub zustand: String,
}

pub struct HinweisBeiseite;

impl Command for HinweisBeiseite {
    const NAME: &'static str = "notice.dismiss";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> = Some(decuma_commands::Freigabeklasse::LedgerWrite);
    const DESCRIPTION: &'static str = "Sets a Hinweis aside (\"Nicht relevant\"), or takes that back.";
    type Payload = BeiseitePayload;
    type Output = Zustand;
    async fn handle(p: BeiseitePayload, ctx: &mut Ctx) -> Result<Zustand, Error> {
        natuerlich(ctx).await?;
        erklaerung_da(ctx, p.jahr).await?;
        let zustand = if p.zurueck { "offen" } else { "beiseite" };
        match (p.id, &p.code) {
            (Some(id), _) => {
                let n = sqlx::query("update est_hinweis set zustand = $2 where id = $1 and zustand <> 'uebernommen'")
                    .bind(id)
                    .bind(zustand)
                    .execute(ctx.db())
                    .await?;
                if n.rows_affected() == 0 {
                    return Err(Error::new(Code::NotFound, "no open Hinweis with this id")
                        .de("Keinen offenen Hinweis mit dieser id."));
                }
            }
            (None, Some(code)) => {
                let sql = if p.zurueck {
                    "update est_erklaerung set beiseite = array_remove(beiseite, $2) where jahr = $1"
                } else {
                    "update est_erklaerung set beiseite = array_append(array_remove(beiseite, $2), $2) where jahr = $1"
                };
                sqlx::query(sql).bind(p.jahr).bind(code).execute(ctx.db()).await?;
            }
            _ => return Err(validation("name id or code", "id oder code angeben")),
        }
        Ok(Zustand {
            zustand: zustand.into(),
        })
    }
}

// --- Reading ------------------------------------------------------------------------------------

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstPunkt")]
pub struct Punkt {
    pub code: String,
    pub text: String,
    pub sperrt: bool,
    pub abschnitt: Option<String>,
    /// The Person (id) the point belongs to where it touches one Person only.
    pub person: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstHinweis")]
pub struct Hinweis {
    /// A stored Hinweis has an id, a rule Hinweis a code.
    pub id: Option<Uuid>,
    pub code: Option<String>,
    /// regel, port, api.
    pub quelle: String,
    #[serde(rename = "title")]
    pub titel: String,
    pub text: String,
    pub norm: String,
    pub wirkung: Decimal,
    #[serde(rename = "state")]
    pub zustand: String,
    /// The Beleg a provider read for this Hinweis.
    pub beleg_id: Option<Uuid>,
    /// The proposed Angabe of a stored Hinweis.
    #[serde(rename = "proposal")]
    pub vorschlag: Option<Vorschlag>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstTeil")]
pub struct Teil {
    pub label: String,
    #[serde(rename = "amount")]
    pub betrag: Decimal,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "PrivatZeile4")]
pub struct Zeile4 {
    pub label: String,
    #[serde(rename = "amount")]
    pub betrag: Decimal,
    pub teile: Vec<Teil>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstSchritt")]
pub struct Schritt {
    pub code: String,
    pub text: String,
    pub href: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Einfach {
    pub satz: String,
    /// None while an open point withholds the estimate (a Rückfrage, a refusal).
    #[serde(rename = "amount")]
    pub betrag: Option<Decimal>,
    /// erstattung, nachzahlung, null.
    #[serde(rename = "direction")]
    pub richtung: String,
    #[serde(rename = "rows")]
    pub zeilen: Vec<Zeile4>,
    #[serde(rename = "next_step")]
    pub naechster_schritt: Schritt,
    pub vergleich: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstFrist")]
pub struct Frist {
    /// None while the duty cannot be determined (an open Rückfrage).
    #[serde(rename = "date")]
    pub datum: Option<chrono::NaiveDate>,
    /// pflicht, antrag, nicht_bestimmbar.
    #[serde(rename = "kind")]
    pub art: PflichtArt,
    pub fall: String,
    /// offen, heute, abgelaufen, unbestimmt.
    pub lage: String,
    pub text: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct AbschnittStand {
    pub abschnitt: String,
    #[serde(rename = "done")]
    pub erledigt: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BelegErwartet {
    /// The Beleg in words, in the caller's language.
    #[serde(rename = "kind")]
    pub art: String,
    /// Its kind in the Belegablage (`Belegart`): lohnsteuerbescheinigung, versicherungsbescheinigung,
    /// spendenquittung, handwerkerrechnung, mietunterlage, rentenbescheinigung, betriebsunterlage,
    /// sonstiges.
    pub belegart: String,
    pub angabe_id: Uuid,
    pub da: bool,
    /// The Belege linked to the Angabe.
    pub beleg_ids: Vec<Uuid>,
    /// What the reading port read from the newest linked Beleg, as fields of the Angabe; empty
    /// when nothing was read. A proposal only: it becomes the Angabe by `input.set` with
    /// herkunft beleg ("Übernehmen").
    #[serde(rename = "read")]
    pub gelesen: Vec<GelesenerWert>,
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
pub struct GelesenerWert {
    /// The field of the Angabe's werte (bruttoarbeitslohn, lohnsteuer, betrag, ...).
    pub feld: String,
    /// The number on the Lohnsteuerbescheinigung, where the field has one.
    #[serde(rename = "number")]
    pub nummer: Option<String>,
    pub wert: Decimal,
    /// gelesen, bitte_pruefen.
    #[serde(rename = "state")]
    pub zustand: String,
    /// The Angabe holds this value already.
    pub uebernommen: bool,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "EstFrage")]
pub struct Frage {
    pub key: String,
    #[serde(rename = "question")]
    pub frage: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct MeldungName {
    pub meldung: String,
    #[serde(rename = "persons")]
    pub personen: Vec<usize>,
    /// The duty of this Meldung and its Frist (none while it cannot be determined).
    pub pflicht: PflichtArt,
    pub frist: Option<chrono::NaiveDate>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "PrivatErklaerung")]
pub struct Erklaerung {
    #[serde(rename = "year")]
    pub jahr: i32,
    pub veranlagungsart: Option<Veranlagungsart>,
    #[serde(rename = "selected")]
    pub gewaehlt: Veranlagungsart,
    pub zusammen_moeglich: bool,
    pub haelftig: bool,
    /// Under Einzelveranlagung of spouses: Person A's share of the § 35a ceilings (0 to 1) both
    /// notified; none for the half each.
    pub aufteilung_35a_a: Option<Decimal>,
    #[serde(rename = "persons")]
    pub personen: Vec<PersonInfo>,
    pub stamm: Vec<Satz>,
    pub angaben: Vec<AngabeInfo>,
    pub abschnitte: Vec<AbschnittStand>,
    /// Sections the stored situation rules out and that hold no Angaben; the app lists them apart
    /// and they can still be opened.
    pub hidden_sections: Vec<String>,
    #[serde(rename = "result")]
    pub ergebnis: Ergebnis,
    pub einfach: Einfach,
    #[serde(rename = "notices")]
    pub hinweise: Vec<Hinweis>,
    pub offene_punkte: Vec<Punkt>,
    /// A case outside the scope was answered yes: the estimate is incomplete.
    #[serde(rename = "incomplete")]
    pub unvollstaendig: bool,
    /// The keys of `ausserhalb_fragen` answered with yes.
    pub ausserhalb: Vec<String>,
    pub ausserhalb_fragen: Vec<Frage>,
    pub belege: Vec<BelegErwartet>,
    pub meldungen: Vec<MeldungName>,
    pub frist: Frist,
    /// "Schätzung nach der Formel des Gesetzes", or "Schätzung ohne Anlage KAP, nach der Formel des
    /// Gesetzes" when a topic is not computed.
    pub schaetzung: String,
    /// Belege are kept and handed in only on request.
    pub belege_hinweis: String,
    /// The installation has a provider for Hinweise from a reading (`notice.create_from_beleg`).
    pub hinweis_lesung: bool,
}

pub struct ErklaerungLesen;

impl Command for ErklaerungLesen {
    const NAME: &'static str = "tax_return.get";
    const DESCRIPTION: &'static str = "The Einkommensteuererklärung of the year: records, the estimate for both Veranlagungsarten in the order of R 2 EStR, the simple result, Hinweise, open points, Frist and the Meldungen.";
    const KIND: decuma_commands::Kind = decuma_commands::Kind::Query;
    type Payload = Jahr;
    type Output = Erklaerung;
    async fn handle(p: Jahr, ctx: &mut Ctx) -> Result<Erklaerung, Error> {
        natuerlich(ctx).await?;
        erklaerung_da(ctx, p.jahr).await?;
        lesen(ctx, p.jahr).await
    }
}

pub(crate) async fn lesen(ctx: &mut Ctx, jahr: i32) -> Result<Erklaerung, Error> {
    let sp = ctx.sprache;
    let (g, e, par) = berechnen(ctx, jahr).await?;
    let mut hinweise = regel_hinweise(&g, &e, &par, sp).map_err(internal)?;
    for h in hinweise.iter_mut() {
        if h.code.as_ref().is_some_and(|c| g.beiseite.contains(c)) {
            h.zustand = "beiseite".into();
        }
    }
    #[allow(clippy::type_complexity)]
    let gespeichert: Vec<(Uuid, String, String, String, sqlx::types::Json<Vorschlag>, String, Option<Uuid>)> = sqlx::query_as(
        "select id, quelle, titel, norm, vorschlag, zustand, beleg_id from est_hinweis where jahr = $1 order by erstellt_am, id",
    )
    .bind(jahr)
    .fetch_all(ctx.db())
    .await?;
    for (id, quelle, titel, norm, vorschlag, zustand, beleg_id) in gespeichert {
        let wirkung = if zustand == "offen" {
            wirkung_vorschlag(ctx, jahr, &vorschlag.0).await.unwrap_or(Z)
        } else {
            Z
        };
        hinweise.push(Hinweis {
            id: Some(id),
            code: None,
            quelle,
            text: titel.clone(),
            titel,
            norm,
            wirkung,
            zustand,
            beleg_id,
            vorschlag: Some(vorschlag.0),
        });
    }
    let mut offene = vec![];
    let relevant = relevante_abschnitte(&g);
    for a in &relevant {
        if !g.erledigt.iter().any(|x| x == a) {
            offene.push(Punkt {
                code: "abschnitt_offen".into(),
                text: {
                    let (en, de) = abschnitt_name(a);
                    tx(
                        sp,
                        format!("Section \"{en}\" is not done yet."),
                        format!("Der Abschnitt „{de}“ ist noch nicht erledigt."),
                    )
                },
                sperrt: false,
                abschnitt: Some((*a).into()),
                person: None,
            });
        }
    }
    let mut belege = belege_erwartet(&g, sp);
    for b in belege.iter_mut().filter(|b| b.da) {
        let felder: Option<Value> = sqlx::query_scalar(
            "select felder from belegdaten where beleg_id = any($1) and quelle = 'port' order by erfasst_am desc limit 1",
        )
        .bind(&b.beleg_ids)
        .fetch_optional(ctx.db())
        .await?;
        if let (Some(f), Some(a)) = (felder, g.angaben.iter().find(|a| a.id == b.angabe_id)) {
            b.gelesen = gelesen(&a.art, &a.werte, &f);
        }
    }
    for b in belege.iter().filter(|b| !b.da) {
        offene.push(Punkt {
            code: "beleg_fehlt".into(),
            text: tx(
                sp,
                format!("A Beleg is missing for {}.", b.art),
                format!("Ein Beleg fehlt für {}.", b.art),
            ),
            sperrt: false,
            abschnitt: None,
            person: None,
        });
    }
    if g.person_a_open {
        offene.push(Punkt {
            code: "person_a_open".into(),
            text: tx(
                sp,
                "Who is Person A on the form? Record the Geschlechtseintrag of both Persons, or name Person A (tax_return.configure, person_a).",
                "Wer ist Person A im Vordruck? Erfasse den Geschlechtseintrag beider Personen oder bestimme Person A (tax_return.configure, person_a).",
            ),
            sperrt: false,
            abschnitt: Some("personen".into()),
            person: None,
        });
    }
    // Employment stated, no Lohnsteuerbescheinigung yet: the document is missing, the sections are
    // open (#71). Persons of the situation are in the order of `personen` (Person A first).
    let lage = gespeicherte_lage(&g).unwrap_or_default();
    for (p, _) in g.personen.iter().zip(&lage.persons).filter(|(p, s)| {
        s.expects_lohnsteuerbescheinigung()
            && !g
                .angaben
                .iter()
                .any(|a| a.art == "lohnsteuerbescheinigung" && a.bezug == Some(p.id))
    }) {
        offene.push(Punkt {
            code: "beleg_fehlt".into(),
            text: tx(
                sp,
                format!("A Beleg is missing for Lohnsteuerbescheinigung ({}).", p.name),
                format!("Ein Beleg fehlt für Lohnsteuerbescheinigung ({}).", p.name),
            ),
            sperrt: false,
            abschnitt: Some("arbeit".into()),
            person: Some(p.id),
        });
    }
    for h in hinweise.iter().filter(|h| h.zustand == "offen" && h.quelle != "regel") {
        offene.push(Punkt {
            code: "hinweis_offen".into(),
            text: h.titel.clone(),
            sperrt: false,
            abschnitt: None,
            person: None,
        });
    }
    for o in &e.offen {
        offene.push(Punkt {
            code: o.code.into(),
            text: offen_text(o, sp),
            sperrt: o.sperrt(),
            abschnitt: None,
            person: o.person.and_then(|i| g.personen.get(i)).map(|p| p.id),
        });
    }
    let f = est_frist(ctx, jahr, &e).await?;
    let lage = f
        .as_ref()
        .and_then(|f| serde_json::to_value(f.lage).ok())
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_else(|| "unbestimmt".into());
    let frist_text = match &f {
        None => tx(
            sp,
            "Whether the Erklärung is mandatory depends on an open question; no deadline is shown until it is answered.",
            "Ob die Erklärung Pflicht ist, hängt an einer offenen Frage; bis zur Antwort nennt das Programm keine Frist.",
        ),
        Some(f) if f.lage == decuma_mandant::fristen::Lage::Offen => tx(
            sp,
            format!("Due on {}.", datum_text(f.abgabe_bis, sp)),
            format!("Abgabe bis {}.", datum_text(f.abgabe_bis, sp)),
        ),
        Some(f) => f.folge.clone().unwrap_or_default(),
    };
    let meldungen = meldungen(&e, jahr, g.personen.len())
        .into_iter()
        .map(|(m, f)| {
            let pf = e
                .meldungen
                .iter()
                .find(|x| x.person == f)
                .map(|x| &x.pflicht)
                .unwrap_or(&e.pflicht);
            MeldungName {
                meldung: m,
                personen: f.map_or((0..g.personen.len()).collect(), |i| vec![i]),
                pflicht: pf.art,
                frist: pf.frist,
            }
        })
        .collect();
    let einfach = einfach(&g, &e, &hinweise, &offene, sp);
    Ok(Erklaerung {
        jahr,
        veranlagungsart: g.veranlagungsart,
        gewaehlt: e.gewaehlt,
        zusammen_moeglich: v::zusammen_moeglich(&g.haushalt),
        haelftig: g.haelftig,
        aufteilung_35a_a: g.haushalt.aufteilung_35a_a,
        hidden_sections: versteckt(&g).into_iter().map(String::from).collect(),
        abschnitte: relevant
            .iter()
            .map(|a| AbschnittStand {
                abschnitt: (*a).into(),
                erledigt: g.erledigt.iter().any(|x| x == a),
            })
            .collect(),
        unvollstaendig: !g.haushalt.ausserhalb.is_empty(),
        ausserhalb: g.haushalt.ausserhalb.clone(),
        ausserhalb_fragen: v::AUSSERHALB
            .iter()
            .map(|(k, f)| Frage {
                key: (*k).into(),
                frage: (*f).into(),
            })
            .collect(),
        frist: Frist {
            datum: f.as_ref().map(|f| f.abgabe_bis),
            art: e.pflicht.art,
            fall: e.pflicht.fall.clone(),
            lage,
            text: frist_text,
        },
        einfach,
        hinweise,
        offene_punkte: offene,
        belege,
        meldungen,
        schaetzung: crate::ohne(&e, sp).map_or_else(
            || {
                tx(
                    sp,
                    "Estimate by the formula of the statute",
                    "Schätzung nach der Formel des Gesetzes",
                )
            },
            |o| {
                format!(
                    "{o}, {}",
                    tx(sp, "by the formula of the statute", "nach der Formel des Gesetzes")
                )
            },
        ),
        belege_hinweis: tx(
            sp,
            "Belege are kept and handed in only when the Finanzamt asks for them.",
            "Belege werden aufbewahrt und nur auf Anforderung des Finanzamts eingereicht.",
        ),
        hinweis_lesung: ctx.services.get::<decuma_ports::Hinweisquelle>().is_ok(),
        personen: g.personen,
        stamm: g.stamm,
        angaben: g.angaben,
        ergebnis: e,
    })
}

/// The name of a section of the interview as the app shows it (en, de).
fn abschnitt_name(a: &str) -> (&'static str, &'static str) {
    match a {
        "personen" => ("Personen", "Personen"),
        "arbeit" => ("Work", "Arbeit"),
        "wege" => ("Commute and home office", "Wege und Homeoffice"),
        "arbeitsmittel" => ("Work equipment and training", "Arbeitsmittel und Fortbildung"),
        "vorsorge" => ("Insurance and provision", "Versicherungen und Vorsorge"),
        "kinder" => ("Children", "Kinder"),
        "spenden" => ("Donations and Kirchensteuer", "Spenden und Kirchensteuer"),
        "haushalt" => ("Household and tradesmen", "Haushalt und Handwerker"),
        "agb" => ("Außergewöhnliche Belastungen", "Außergewöhnliche Belastungen"),
        "vermietung" => ("Letting", "Vermietung"),
        "renten" => ("Pensions", "Renten"),
        "betriebe" => ("Betriebe", "Betriebe"),
        "kapital" => ("Capital income", "Kapitalvermögen"),
        _ => ("Closing check", "Abschlussprüfung"),
    }
}

/// The stored situation of the year (`input.set` kind situation), if any.
fn gespeicherte_lage(g: &Geladen) -> Option<Situation> {
    g.angaben
        .iter()
        .rev()
        .find(|a| a.art == "situation")
        .and_then(|a| serde_json::from_value(a.werte.clone()).ok())
}

/// Sections the situation rules out, unless they hold Angaben.
fn versteckt(g: &Geladen) -> Vec<&'static str> {
    let Some(s) = gespeicherte_lage(g) else { return vec![] };
    let h = &g.haushalt;
    let daten = |a: &str| match a {
        "arbeit" | "wege" | "arbeitsmittel" => h.personen.iter().any(|p| !p.lohn.is_empty()),
        _ => serde_json::to_value(v::ohne(h, a)).ok() != serde_json::to_value(h).ok(),
    };
    interview::sections_not_applicable(&s)
        .into_iter()
        .filter(|a| !daten(a))
        .collect()
}

fn relevante_abschnitte(g: &Geladen) -> Vec<&'static str> {
    let weg = versteckt(g);
    let mut v = relevante_abschnitte_alle(g);
    v.retain(|a| !weg.contains(a));
    v
}

fn relevante_abschnitte_alle(g: &Geladen) -> Vec<&'static str> {
    let h = &g.haushalt;
    let mut v = vec!["personen"];
    let works = gespeicherte_lage(g).is_some_and(|s| s.persons.iter().any(|p| p.works()));
    if works || h.personen.iter().any(|p| !p.lohn.is_empty()) {
        v.extend(["arbeit", "wege", "arbeitsmittel"]);
    }
    v.extend(["vorsorge", "kinder", "spenden", "haushalt", "agb"]);
    if g.stamm.iter().any(|s| s.art == "mietobjekt") {
        v.push("vermietung");
    }
    if g.stamm.iter().any(|s| s.art == "rente") {
        v.push("renten");
    }
    if !g.betriebe.is_empty() {
        v.push("betriebe");
    }
    v.extend(["kapital", "pruefung"]);
    v
}

fn belege_erwartet(g: &Geladen, sp: Sprache) -> Vec<BelegErwartet> {
    g.angaben
        .iter()
        .filter_map(|a| {
            let (belegart, en, de) = match a.art.as_str() {
                "lohnsteuerbescheinigung" => (
                    "lohnsteuerbescheinigung",
                    "Lohnsteuerbescheinigung",
                    "Lohnsteuerbescheinigung",
                ),
                "mietobjekt_jahr" => (
                    "mietunterlage",
                    "Documents of the let property",
                    "Belege des Mietobjekts",
                ),
                "rente_jahr" => (
                    "rentenbescheinigung",
                    "Rentenbezugsmitteilung",
                    "Rentenbezugsmitteilung",
                ),
                "steuerbescheinigung" => (
                    "sonstiges",
                    "Steuerbescheinigung of the bank",
                    "Steuerbescheinigung der Bank",
                ),
                "gewinn" => (
                    "betriebsunterlage",
                    "Gewinnermittlung of the Betrieb",
                    "Gewinnermittlung des Betriebs",
                ),
                "aufwand" => match a.werte["art"].as_str()? {
                    "spende" => ("spendenquittung", "Zuwendungsbestätigung", "Zuwendungsbestätigung"),
                    "sonstige_vorsorge" => (
                        "versicherungsbescheinigung",
                        "Statement of the insurance",
                        "Bescheinigung der Versicherung",
                    ),
                    "handwerker" | "haushaltsnahe_dienstleistung" | "minijob" => (
                        "handwerkerrechnung",
                        "Invoice of the tradesman or household service",
                        "Rechnung der Handwerker und haushaltsnahen Dienstleistungen",
                    ),
                    "kinderbetreuung" => ("sonstiges", "Invoice of the childcare", "Rechnung der Kinderbetreuung"),
                    "krankheitskosten" => ("sonstiges", "Medical cost receipts", "Belege der Krankheitskosten"),
                    _ => return None,
                },
                _ => return None,
            };
            Some(BelegErwartet {
                art: tx(sp, en, de),
                belegart: belegart.into(),
                angabe_id: a.id,
                da: !a.beleg_ids.is_empty(),
                beleg_ids: a.beleg_ids.clone(),
                gelesen: vec![],
            })
        })
        .collect()
}

/// The numbers of the Lohnsteuerbescheinigung the Angabe takes, by field (kb
/// einkommensteuer/anlage-n-arbeitnehmer.md, table "Lohnsteuerbescheinigung und ihr Weg in die
/// Erklärung"; BMF, Muster für den Ausdruck der elektronischen Lohnsteuerbescheinigung 2025 vom
/// 20.02.2025). Nr. 17 and 18 both reduce the Entfernungspauschale and are one field.
const LSTB_NUMMERN: &[(&str, &[&str])] = &[
    ("bruttoarbeitslohn", &["3"]),
    ("lohnsteuer", &["4"]),
    ("solidaritaetszuschlag", &["5"]),
    ("kirchensteuer", &["6"]),
    ("arbeitgeber_fahrten", &["17", "18"]),
    ("rv_arbeitgeber", &["22a"]),
    ("rv_arbeitnehmer", &["23a"]),
    ("kv", &["25"]),
    ("pv", &["26"]),
    ("av", &["27"]),
];

/// The read fields of a Belegdaten record as fields of the Angabe they support: the numbers of a
/// Lohnsteuerbescheinigung (`felder.lohnsteuerbescheinigung`), else the amount (`felder.brutto`)
/// of a cost or of a Rente.
fn gelesen(art: &str, werte: &Value, felder: &Value) -> Vec<GelesenerWert> {
    let wert = |f: &Value| -> Option<(Decimal, String)> {
        let w = match &f["wert"] {
            Value::String(x) => x.parse().ok()?,
            Value::Number(x) => x.to_string().parse().ok()?,
            _ => return None,
        };
        Some((w, f["zustand"].as_str().unwrap_or("bitte_pruefen").to_string()))
    };
    let mut out = vec![];
    let mut push = |feld: &str, nummer: Option<String>, (w, zustand): (Decimal, String)| {
        let da = werte[feld]
            .as_str()
            .and_then(|x| x.parse::<Decimal>().ok())
            .or_else(|| werte[feld].as_f64().and_then(|x| Decimal::try_from(x).ok()));
        out.push(GelesenerWert {
            feld: feld.into(),
            nummer,
            wert: w,
            zustand,
            uebernommen: da == Some(w),
        });
    };
    match art {
        "lohnsteuerbescheinigung" => {
            let l = &felder["lohnsteuerbescheinigung"];
            for (feld, nummern) in LSTB_NUMMERN {
                let teile: Vec<(Decimal, String)> = nummern.iter().filter_map(|n| wert(&l[*n])).collect();
                if teile.is_empty() {
                    continue;
                }
                let summe = teile.iter().map(|t| t.0).sum();
                let zustand = if teile.iter().all(|t| t.1 == "gelesen") {
                    "gelesen"
                } else {
                    "bitte_pruefen"
                };
                push(feld, Some(nummern.join(", ")), (summe, zustand.into()));
            }
        }
        "aufwand" | "rente_jahr" => {
            if let Some(x) = wert(&felder["brutto"]) {
                push(if art == "aufwand" { "betrag" } else { "jahresbetrag" }, None, x);
            }
        }
        _ => {}
    }
    out
}

/// The rule Hinweise (computed on read): each with title, norm and its effect in euro.
fn regel_hinweise(
    g: &Geladen,
    e: &Ergebnis,
    p: &Parameter,
    sp: Sprache,
) -> Result<Vec<Hinweis>, decuma_einkommensteuer::Fehlt> {
    let mut out = vec![];
    let mut push = |code: &str, titel: String, text: String, norm: &str, wirkung: Decimal| {
        out.push(Hinweis {
            id: None,
            code: Some(code.into()),
            quelle: "regel".into(),
            titel,
            text,
            norm: norm.into(),
            // never "-0" on a screen
            wirkung: if wirkung.is_zero() { Z } else { wirkung },
            zustand: "offen".into(),
            beleg_id: None,
            vorschlag: None,
        });
    };
    if let Some(u) = e.unterschied {
        let (en, de) = if u > Z {
            (
                format!(
                    "With joint assessment the Einkommensteuer is {} lower than with separate assessment (§ 26b, § 32a Abs. 5 EStG).",
                    eur(u, Sprache::En)
                ),
                format!(
                    "Bei Zusammenveranlagung ist die Einkommensteuer um {} niedriger als bei Einzelveranlagung (§ 26b, § 32a Abs. 5 EStG).",
                    eur(u, Sprache::De)
                ),
            )
        } else if u < Z {
            (
                format!(
                    "With separate assessment the Einkommensteuer is {} lower than with joint assessment (§ 26a EStG).",
                    eur(-u, Sprache::En)
                ),
                format!(
                    "Bei Einzelveranlagung ist die Einkommensteuer um {} niedriger als bei Zusammenveranlagung (§ 26a EStG).",
                    eur(-u, Sprache::De)
                ),
            )
        } else {
            (
                "Joint and separate assessment give the same Einkommensteuer.".into(),
                "Zusammen- und Einzelveranlagung ergeben dieselbe Einkommensteuer.".into(),
            )
        };
        push(
            "vergleich_veranlagungsart",
            tx(
                sp,
                "Comparison of the Veranlagungsarten",
                "Vergleich der Veranlagungsarten",
            ),
            tx(sp, en, de),
            "§§ 26, 26a, 26b EStG",
            u,
        );
    }
    if let Some(r) = e.gewaehlte() {
        if r.sonderausgaben.sonstige_vorsorge > Z && r.sonderausgaben.sonstige_vorsorge_wirkung == Z {
            push(
                "wirkt_sich_nicht_aus_vorsorge",
                tx(
                    sp,
                    "Further insurance contributions have no effect",
                    "Weitere Versicherungsbeiträge wirken sich nicht aus",
                ),
                tx(
                    sp,
                    "Further insurance contributions have no effect because the basic contributions already exceed the maximum (§ 10 Abs. 4 Satz 4 EStG).",
                    "Weitere Versicherungsbeiträge wirken sich nicht aus, weil die Basisbeiträge den Höchstbetrag bereits übersteigen (§ 10 Abs. 4 Satz 4 EStG).",
                ),
                "§ 10 Abs. 4 Satz 4 EStG",
                Z,
            );
        }
        if r.krankheitskosten > Z && r.aussergewoehnliche_belastungen == Z {
            push(
                "wirkt_sich_nicht_aus_krankheitskosten",
                tx(
                    sp,
                    "Medical costs have no effect",
                    "Krankheitskosten wirken sich nicht aus",
                ),
                tx(
                    sp,
                    format!(
                        "Medical costs count only above {} (§ 33 Abs. 3 EStG).",
                        eur(r.zumutbare_belastung, Sprache::En)
                    ),
                    format!(
                        "Krankheitskosten wirken sich erst oberhalb von {} aus (§ 33 Abs. 3 EStG).",
                        eur(r.zumutbare_belastung, Sprache::De)
                    ),
                ),
                "§ 33 Abs. 3 EStG",
                Z,
            );
        }
        if let Some(e35) = &r.ermaessigung_35 {
            let gs: Decimal = e
                .betriebe
                .iter()
                .filter_map(|b| b.gewerbesteuer.as_ref().map(|g| g.gewerbesteuer))
                .sum();
            push(
                "gewerbesteuer_belastung",
                tx(
                    sp,
                    "Gewerbesteuer that remains",
                    "Gewerbesteuer, die als Belastung bleibt",
                ),
                tx(
                    sp,
                    format!(
                        "The Gewerbesteuer of {} lowers the Einkommensteuer by {}; {} remain as a burden (§ 35 Abs. 1 EStG).",
                        eur(gs, Sprache::En),
                        eur(e35.ermaessigung, Sprache::En),
                        eur(gs - e35.ermaessigung, Sprache::En)
                    ),
                    format!(
                        "Die Gewerbesteuer von {} mindert die Einkommensteuer um {}; {} bleiben als Belastung (§ 35 Abs. 1 EStG).",
                        eur(gs, Sprache::De),
                        eur(e35.ermaessigung, Sprache::De),
                        eur(gs - e35.ermaessigung, Sprache::De)
                    ),
                ),
                "§ 35 Abs. 1 EStG",
                -(gs - e35.ermaessigung),
            );
        }
    }
    for (i, person) in g.haushalt.personen.iter().enumerate() {
        if person.lohn.is_empty() {
            continue;
        }
        let pb = p.d("arbeitnehmer", "pauschbetrag")?;
        let eigene = eigene_werbungskosten(p, person)?;
        if eigene < pb {
            push(
                &format!("wirkt_sich_nicht_aus_werbungskosten_{}", if i == 0 { "a" } else { "b" }),
                tx(
                    sp,
                    "Werbungskosten below the Pauschbetrag",
                    "Werbungskosten unter dem Pauschbetrag",
                ),
                tx(
                    sp,
                    format!(
                        "{}: Werbungskosten of {} lie below the Arbeitnehmer-Pauschbetrag of {}; a further entry counts only above {} more (§ 9a EStG).",
                        g.personen[i].name,
                        eur(eigene, Sprache::En),
                        eur(pb, Sprache::En),
                        eur(pb - eigene, Sprache::En)
                    ),
                    format!(
                        "{}: Werbungskosten von {} liegen unter dem Arbeitnehmer-Pauschbetrag von {}; eine weitere Eingabe wirkt sich erst aus, wenn noch {} dazukommen (§ 9a EStG).",
                        g.personen[i].name,
                        eur(eigene, Sprache::De),
                        eur(pb, Sprache::De),
                        eur(pb - eigene, Sprache::De)
                    ),
                ),
                "§ 9a Satz 1 Nr. 1 Buchst. a EStG",
                Z,
            );
        }
    }
    for va in &e.anlagen_v {
        let a = &va.anschaffungsnah;
        if a.summe_im_zeitraum > Z || a.zeitraum_bis.year() >= g.jahr {
            push(
                &format!("grenze_15_prozent_{}", va.objekt + 1),
                tx(sp, "15-Prozent-Regel", "15-Prozent-Regel"),
                tx(
                    sp,
                    format!(
                        "Repairs since the purchase: {} net. From {} until {} they would count only through the depreciation (§ 6 Abs. 1 Nr. 1a EStG).",
                        eur(a.summe_im_zeitraum, Sprache::En),
                        eur(a.grenze, Sprache::En),
                        datum_text(a.zeitraum_bis, Sprache::En)
                    ),
                    format!(
                        "Instandsetzungen seit dem Kauf: {} ohne Umsatzsteuer. Ab {} bis zum {} wären sie nur über die Abschreibung abziehbar (§ 6 Abs. 1 Nr. 1a EStG).",
                        eur(a.summe_im_zeitraum, Sprache::De),
                        eur(a.grenze, Sprache::De),
                        datum_text(a.zeitraum_bis, Sprache::De)
                    ),
                ),
                "§ 6 Abs. 1 Nr. 1a EStG",
                Z,
            );
        }
        if let Some(vb) = &va.verbilligt
            && vb.kuerzung_prozent.is_some()
        {
            push(
                &format!("miete_unter_quote_{}", va.objekt + 1),
                tx(sp, "Rent below the local rent", "Miete unter der ortsüblichen Miete"),
                tx(
                    sp,
                    format!(
                        "The rent is {} percent of the local rent; the Werbungskosten are reduced (§ 21 Abs. 2 EStG).",
                        vb.quote_prozent
                    ),
                    format!(
                        "Die Miete beträgt {} Prozent der ortsüblichen Miete; die Werbungskosten werden gekürzt (§ 21 Abs. 2 EStG).",
                        vb.quote_prozent.to_string().replace('.', ",")
                    ),
                ),
                "§ 21 Abs. 2 EStG",
                Z,
            );
        }
    }
    // What the further Einkünfte cost: the outcome without Anlage V, S, G and R minus with them.
    let weitere = !g.haushalt.mietobjekte.is_empty() || g.haushalt.personen.iter().any(|x| !x.betriebe.is_empty());
    if weitere {
        let ohne = v::ohne(&v::ohne(&g.haushalt, "vermietung"), "betriebe");
        let ohne_e = v::veranlagen(p, &ohne)?;
        let w = v::ausgang(&ohne_e) - v::ausgang(e);
        push(
            "weitere_einkuenfte",
            tx(
                sp,
                "What the further Einkünfte cost",
                "Was die weiteren Einkünfte kosten",
            ),
            tx(
                sp,
                format!(
                    "The income from letting and from the Betriebe raises the tax by {}.",
                    eur(w, Sprache::En)
                ),
                format!(
                    "Die Einkünfte aus Vermietung und aus den Betrieben erhöhen die Steuer um {}.",
                    eur(w, Sprache::De)
                ),
            ),
            "§ 2 Abs. 1 EStG",
            -w,
        );
    }
    let (en, de) = match e.pflicht.art {
        PflichtArt::Pflicht => (
            format!(
                "An Einkommensteuererklärung is mandatory ({}); it is due on {}.",
                e.pflicht.fall,
                datum_opt(e.pflicht.frist, Sprache::En)
            ),
            format!(
                "Eine Einkommensteuererklärung ist abzugeben ({}), bis {}.",
                e.pflicht.fall,
                datum_opt(e.pflicht.frist, Sprache::De)
            ),
        ),
        PflichtArt::Antrag => (
            format!(
                "The Erklärung is an Antrag (§ 46 Abs. 2 Nr. 8 EStG); it must arrive by {}.",
                datum_opt(e.pflicht.frist, Sprache::En)
            ),
            format!(
                "Die Erklärung ist ein Antrag (§ 46 Abs. 2 Nr. 8 EStG); sie muss bis {} eingehen.",
                datum_opt(e.pflicht.frist, Sprache::De)
            ),
        ),
        PflichtArt::NichtBestimmbar => (
            "Whether the Erklärung is mandatory cannot be determined from your entries yet; answer the open question, then the deadline is shown.".to_string(),
            "Ob die Erklärung Pflicht ist, lässt sich aus deinen Angaben noch nicht bestimmen; beantworte die offene Frage, dann steht hier die Frist.".to_string(),
        ),
    };
    push(
        "pflicht_frist",
        tx(sp, "Pflicht or Antrag", "Pflicht oder Antrag"),
        tx(sp, en, de),
        &e.pflicht.fall,
        Z,
    );
    Ok(out)
}

fn einfach(g: &Geladen, e: &Ergebnis, hinweise: &[Hinweis], offene: &[Punkt], sp: Sprache) -> Einfach {
    let ihr = g.personen.len() == 2;
    let betrag = v::ausgang(e);
    let zurueck = e.offen.iter().any(|o| o.withholds_estimate());
    let (richtung, satz) = if zurueck {
        (
            "offen",
            tx(
                sp,
                "The estimate follows once the open points are settled.",
                "Die Schätzung folgt, sobald die offenen Punkte geklärt sind.",
            ),
        )
    } else if betrag > Z {
        (
            "erstattung",
            tx(
                sp,
                format!("You will probably get back {}.", eur(betrag, Sprache::En)),
                if ihr {
                    format!("Ihr bekommt voraussichtlich {} zurück.", eur(betrag, Sprache::De))
                } else {
                    format!("Du bekommst voraussichtlich {} zurück.", eur(betrag, Sprache::De))
                },
            ),
        )
    } else if betrag < Z {
        (
            "nachzahlung",
            tx(
                sp,
                format!("You will probably pay {}.", eur(-betrag, Sprache::En)),
                if ihr {
                    format!("Ihr zahlt voraussichtlich {} nach.", eur(-betrag, Sprache::De))
                } else {
                    format!("Du zahlst voraussichtlich {} nach.", eur(-betrag, Sprache::De))
                },
            ),
        )
    } else {
        (
            "null",
            tx(
                sp,
                "Probably nothing to pay and nothing back.",
                "Voraussichtlich keine Nachzahlung und keine Erstattung.",
            ),
        )
    };
    let rechnungen: Vec<&v::Rechnung> = match e.gewaehlte() {
        Some(r) => vec![r],
        None => e.einzeln.iter().collect(),
    };
    let s = |f: fn(&v::Rechnung) -> Decimal| -> Decimal { rechnungen.iter().map(|r| f(r)).sum() };
    let zeilen = vec![
        Zeile4 {
            label: tx(sp, "Income", "Einkünfte"),
            betrag: s(|r| r.summe_der_einkuenfte),
            teile: vec![
                Teil {
                    label: tx(sp, "Wages after Werbungskosten", "Arbeitslohn nach Werbungskosten"),
                    betrag: s(|r| r.einkuenfte.iter().map(|x| x.nichtselbstaendig).sum()),
                },
                Teil {
                    label: tx(sp, "Letting", "Vermietung"),
                    betrag: s(|r| r.einkuenfte.iter().map(|x| x.vermietung).sum()),
                },
                Teil {
                    label: tx(sp, "Betriebe", "Betriebe"),
                    betrag: s(|r| r.einkuenfte.iter().map(|x| x.selbstaendig + x.gewerbe).sum()),
                },
                Teil {
                    label: tx(sp, "Pensions", "Renten"),
                    betrag: s(|r| r.einkuenfte.iter().map(|x| x.sonstige).sum()),
                },
            ],
        },
        Zeile4 {
            label: tx(sp, "Deductions", "Abzüge"),
            betrag: s(|r| r.summe_der_einkuenfte - r.zu_versteuerndes_einkommen),
            teile: vec![
                Teil {
                    label: tx(sp, "Sonderausgaben", "Sonderausgaben"),
                    betrag: s(|r| r.sonderausgaben.summe),
                },
                Teil {
                    label: tx(sp, "Extraordinary costs", "Außergewöhnliche Belastungen"),
                    betrag: s(|r| r.aussergewoehnliche_belastungen),
                },
            ],
        },
        Zeile4 {
            label: tx(sp, "Tax", "Steuer"),
            betrag: s(v::Rechnung::steuer_gesamt),
            teile: vec![
                Teil {
                    label: tx(sp, "Einkommensteuer", "Einkommensteuer"),
                    betrag: s(|r| r.festzusetzende_einkommensteuer),
                },
                Teil {
                    label: tx(sp, "Solidaritätszuschlag", "Solidaritätszuschlag"),
                    betrag: s(|r| r.solidaritaetszuschlag),
                },
                Teil {
                    label: tx(sp, "Kirchensteuer", "Kirchensteuer"),
                    betrag: s(|r| r.kirchensteuer.unwrap_or(Z)),
                },
            ],
        },
        Zeile4 {
            label: tx(sp, "Already paid", "Schon gezahlt"),
            betrag: s(|r| r.lohnsteuer + r.solz_einbehalten + r.kirchensteuer_einbehalten),
            teile: vec![Teil {
                label: tx(sp, "Lohnsteuer", "Lohnsteuer"),
                betrag: s(|r| r.lohnsteuer),
            }],
        },
    ];
    let jahr = g.jahr;
    let naechster_schritt = if let Some(p) = offene.iter().find(|p| p.code == "abschnitt_offen") {
        let a = p.abschnitt.clone().unwrap_or_default();
        Schritt {
            code: "abschnitt".into(),
            text: p.text.clone(),
            href: format!("#/privat/est/{a}"),
        }
    } else if hinweise.iter().any(|h| h.zustand == "offen" && h.quelle != "regel") {
        Schritt {
            code: "hinweise".into(),
            text: tx(sp, "Look at the open Hinweise.", "Offene Hinweise ansehen."),
            href: "#/privat/est/ergebnis".into(),
        }
    } else if offene.iter().any(|p| p.code == "beleg_fehlt") {
        Schritt {
            code: "belege".into(),
            text: tx(sp, "Add the missing Belege.", "Fehlende Belege ergänzen."),
            href: "#/belege".into(),
        }
    } else {
        Schritt {
            code: "freigeben".into(),
            text: tx(sp, "Check and release", "Prüfen und freigeben"),
            href: format!("#/steuern/est-{jahr}/freigabe"),
        }
    };
    let vergleich = hinweise
        .iter()
        .find(|h| h.code.as_deref() == Some("vergleich_veranlagungsart"))
        .map(|h| h.text.clone());
    Einfach {
        satz,
        betrag: (!zurueck).then_some(betrag),
        richtung: richtung.into(),
        zeilen,
        naechster_schritt,
        vergleich,
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WirkungPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// A section: the outcome with its Angaben against without them.
    #[serde(default)]
    pub abschnitt: Option<String>,
    /// An Angabe not stored (the proposal of a Hinweis): the outcome with it added against the
    /// outcome now. Nothing is written.
    #[serde(default)]
    pub proposal: Option<Vorschlag>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct WirkungOut {
    pub abschnitt: Option<String>,
    /// Outcome (Erstattung positive) with the Angaben of the section, or with the proposal.
    pub mit: Decimal,
    #[serde(rename = "without")]
    pub ohne: Decimal,
    pub wirkung: Decimal,
}

pub struct Wirkung;

impl Command for Wirkung {
    const NAME: &'static str = "tax_return.effect";
    const DESCRIPTION: &'static str = "The effect in euro of one section (the outcome with its Angaben minus without them) or of a proposed Angabe (the outcome with it added minus the outcome now), computed by the engine; writes nothing.";
    const KIND: decuma_commands::Kind = decuma_commands::Kind::Query;
    type Payload = WirkungPayload;
    type Output = WirkungOut;
    async fn handle(p: WirkungPayload, ctx: &mut Ctx) -> Result<WirkungOut, Error> {
        natuerlich(ctx).await?;
        erklaerung_da(ctx, p.jahr).await?;
        let (g, e, par) = berechnen(ctx, p.jahr).await?;
        let (mit, ohne) = match (&p.abschnitt, &p.proposal) {
            (Some(a), None) if v::ABSCHNITTE.contains(&a.as_str()) => {
                let ohne = v::veranlagen(&par, &v::ohne(&g.haushalt, a)).map_err(internal)?;
                (v::ausgang(&e), v::ausgang(&ohne))
            }
            (Some(a), None) => {
                return Err(validation(
                    format!("unknown section {a}"),
                    format!("Unbekannter Abschnitt {a}"),
                ));
            }
            (None, Some(v)) => mit_ohne(ctx, p.jahr, v).await?,
            _ => {
                return Err(validation(
                    "name abschnitt or proposal",
                    "abschnitt oder proposal angeben",
                ));
            }
        };
        Ok(WirkungOut {
            abschnitt: p.abschnitt,
            mit,
            ohne,
            wirkung: mit - ohne,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EstQuestionsPayload")]
pub struct FragenPayload {
    #[serde(rename = "year")]
    pub jahr: i32,
    /// The situation to plan for, possibly partial; absent: the household's stored situation
    /// (`input.set` kind situation; none stored: nothing settled yet).
    #[serde(default)]
    pub situation: Option<Situation>,
}

pub struct Fragen;

impl Command for Fragen {
    const NAME: &'static str = "tax_return.questions";
    const DESCRIPTION: &'static str = "What to ask a person for the Einkommensteuererklärung: from a typed, possibly partial situation (15 Merkmale), the next Merkmal to settle and the applicable Anlagen with lines, questions, documents and Werbungskosten items, each with its source, plus the facts the rules decide and the points left open. Deterministic.";
    const KIND: decuma_commands::Kind = decuma_commands::Kind::Query;
    type Payload = FragenPayload;
    type Output = Plan;
    async fn handle(p: FragenPayload, ctx: &mut Ctx) -> Result<Plan, Error> {
        jahr_angeboten(p.jahr)?;
        let s = match p.situation {
            Some(s) => s,
            None => {
                natuerlich(ctx).await?;
                erklaerung_da(ctx, p.jahr).await?;
                gespeicherte_lage(&laden(ctx, p.jahr).await?).unwrap_or_default()
            }
        };
        let par = parameter(ctx, p.jahr).await?;
        interview::plan(&par, &s).map_err(internal)
    }
}
