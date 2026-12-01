//! Regeln (ADR 0010, 0030): when an Event of this type happens and this condition holds, issue
//! that Command, as Actor Regel, within the Freigaberichtlinie. A Command the policy does not
//! allow alone becomes a pending confirmation. The engine is a consumer of the outbox.

use chrono::{DateTime, Duration, Utc};
use decuma_commands::bedingung::{Bedingung, Feldtyp, Op};
use decuma_commands::liste::{Liste, Listenabfrage, Spalten};
use decuma_commands::outbox::{Consumer, Event};
use decuma_commands::{
    Actor, BoxFuture, Call, Code, Command, Ctx, Error, Executor, Freigabeklasse, Kind, Registry, Scope, Sprache, Target,
};
use decuma_core::Uuid;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::ereignisse::{self, Typ};

/// Events of a Command a Regel issued count one level deeper; at this depth the Regel pauses.
pub const MAX_TIEFE: i64 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RegelArt")]
#[serde(rename_all = "snake_case")]
pub enum Art {
    Kontierungsregel,
    Automatisierung,
    WebhookAktion,
}

impl Art {
    fn as_str(self) -> &'static str {
        match self {
            Art::Kontierungsregel => "kontierungsregel",
            Art::Automatisierung => "automatisierung",
            Art::WebhookAktion => "webhook_aktion",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Aktion {
    /// A Mandant Command of the registry.
    pub command: String,
    /// A template: `"{{feld}}"` becomes the field's value, `{{feld}}` inside a text its text.
    pub payload: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RegelDaten {
    pub name: String,
    #[serde(rename = "kind")]
    pub art: Art,
    /// An event type of `event.types`.
    #[serde(rename = "trigger")]
    pub ausloeser: String,
    #[serde(default)]
    #[serde(rename = "condition")]
    pub bedingung: Option<Bedingung>,
    #[serde(rename = "action")]
    pub aktion: Aktion,
}

fn ungueltig(en: String, de: String) -> Error {
    Error::new(Code::Validation, en)
        .de(de)
        .next("Use the event types and fields of event.types and a Command of the registry.")
        .next_de("Nimm Ereignistypen und Felder aus der Liste der Ereignistypen (event.types) und einen Befehl aus der Liste der Befehle.")
}

fn platzhalter(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => {
            let mut rest = s.as_str();
            while let Some(i) = rest.find("{{") {
                let Some(j) = rest[i..].find("}}") else { break };
                out.push(rest[i + 2..i + j].trim().to_string());
                rest = &rest[i + j + 2..];
            }
        }
        Value::Array(a) => a.iter().for_each(|x| platzhalter(x, out)),
        Value::Object(o) => o.values().for_each(|x| platzhalter(x, out)),
        _ => {}
    }
}

/// Fills a payload template with the values of an Event.
pub fn einsetzen(v: &Value, w: &Map<String, Value>) -> Value {
    match v {
        Value::String(s) => {
            let t = s.trim();
            if t.starts_with("{{") && t.ends_with("}}") && t.matches("{{").count() == 1 {
                return w.get(t[2..t.len() - 2].trim()).cloned().unwrap_or(Value::Null);
            }
            let mut s = s.clone();
            for (k, x) in w {
                let text = match x {
                    Value::String(t) => t.clone(),
                    other => other.to_string(),
                };
                s = s.replace(&format!("{{{{{k}}}}}"), &text);
            }
            Value::String(s)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| einsetzen(x, w)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), einsetzen(x, w))).collect()),
        other => other.clone(),
    }
}

impl RegelDaten {
    /// Names an unknown event type, field or Command (`validation`).
    pub fn pruefen(&self, registry: &Registry) -> Result<&'static Typ, Error> {
        let typ = ereignisse::typ(&self.ausloeser).ok_or_else(|| {
            ungueltig(
                format!("unknown event type {:?}", self.ausloeser),
                format!("Unbekannter Ereignistyp {:?}.", self.ausloeser),
            )
        })?;
        if let Some(b) = &self.bedingung {
            b.pruefen(typ.felder)?;
        }
        let c = &self.aktion.command;
        let ok = registry
            .get(c)
            // Not a person's or the installation's Command, and one of a Freigabeklasse (ADR 0052).
            .is_some_and(|e| {
                e.kind == Kind::Command
                    && e.scope == Scope::Mandant
                    && !e.human_inhaber_only
                    && !e.fuer_team
                    && e.run_by == decuma_commands::RunBy::Anyone
                    && e.freigabeklasse.is_some()
                    && e.name != decuma_commands::batch::NAME
            });
        if !ok {
            return Err(ungueltig(
                format!("unknown Command {c:?}, or one a Regel cannot issue"),
                format!("Unbekannter Befehl {c:?}, oder einer, den eine Regel nicht ausführen kann."),
            ));
        }
        // A Regel that takes back Regeln is a loop by design (Work 1b).
        if registry.get(c).and_then(|e| e.freigabeklasse) == Some(Freigabeklasse::Sammelkorrektur)
            || c == "rule.apply_again"
        {
            return Err(Error::new(Code::Validation, format!("a Regel cannot issue {c}"))
                .de(format!("Eine Regel kann {c} nicht ausführen."))
                .next("Choose another action.")
                .next_de("andere Aktion wählen"));
        }
        if self.art == Art::WebhookAktion && c != "webhook.send" {
            return Err(ungueltig(
                "a Webhook-Aktion issues webhook.send".into(),
                "Eine Webhook-Aktion führt webhook.send aus.".into(),
            ));
        }
        let mut p = vec![];
        platzhalter(&self.aktion.payload, &mut p);
        if let Some(f) = p.iter().find(|f| !typ.felder.iter().any(|(n, _)| n == f)) {
            return Err(ungueltig(
                format!("unknown field {f:?} in the payload template"),
                format!("Unbekanntes Feld {f:?} in der Vorlage."),
            ));
        }
        Ok(typ)
    }

    /// The Freigabeklasse of the action's Command.
    pub(crate) fn klasse(&self, registry: &Registry) -> Option<Freigabeklasse> {
        registry.get(&self.aktion.command).and_then(|e| e.freigabeklasse)
    }

    /// The Regel as a sentence in the language of the request, without Command names.
    pub fn satz(&self, sp: Sprache) -> String {
        let wenn = ereignisse::typ(&self.ausloeser).map_or(self.ausloeser.as_str(), |t| t.beschreibung(sp));
        let dann = aktion_wort(&self.aktion.command, sp);
        let feld = |f: &str| ereignisse::feld_wort(f, sp);
        match (&self.bedingung, sp) {
            (Some(b), Sprache::De) => format!("Wenn {wenn} und {}, dann {dann}.", b.satz(sp, &feld)),
            (Some(b), Sprache::En) => format!("When {wenn} and {}, then {dann}.", b.satz(sp, &feld)),
            (None, Sprache::De) => format!("Wenn {wenn}, dann {dann}."),
            (None, Sprache::En) => format!("When {wenn}, then {dann}."),
        }
    }

    pub fn pruefsumme(&self) -> String {
        let t = serde_jcs::to_string(self).expect("a Regel serialises");
        hex::encode(Sha256::digest(t.as_bytes()))
    }

    pub(crate) fn gilt(&self, typ: &Typ, w: &Map<String, Value>) -> bool {
        self.bedingung.as_ref().is_none_or(|b| b.gilt(w, typ.felder))
    }
}

/// The action of a Regel in words. A person never reads a Command name (D-262); a Command
/// without words reads as "eine Aktion ausführen", its name stays in the Regel's data.
pub fn aktion_wort(command: &str, sp: Sprache) -> &'static str {
    let (en, de) = match command {
        "buchung.record" => ("book the Beleg", "den Beleg buchen"),
        "buchung.post" => ("post a Buchung", "eine Buchung buchen"),
        "bank_transaction.assign_matching" => ("match the fitting bank transactions", "passende Bankumsätze zuordnen"),
        "bank_transaction.assign" => ("match the bank transaction", "den Bankumsatz zuordnen"),
        "webhook.send" => ("send a webhook", "einen Webhook senden"),
        "invoice.issue" => ("issue the Rechnung", "die Rechnung ausstellen"),
        "invoice.send" => ("send the Rechnung", "die Rechnung senden"),
        "recurring_invoice.execute" => ("create the recurring Rechnung", "die wiederkehrende Rechnung erstellen"),
        "dunning_notice.create" => ("create a Mahnung", "eine Mahnung erstellen"),
        "dunning_notice.send" => ("send the Mahnung", "die Mahnung senden"),
        "beleg.assign" => ("attach the Beleg to a Buchung", "den Beleg einer Buchung zuordnen"),
        "case.resolve_without_buchung" => (
            "close the Vorgang without a Buchung",
            "den Vorgang ohne Buchung erledigen",
        ),
        "question.answer" => ("answer the Rückfrage", "die Rückfrage beantworten"),
        "payment.record" => ("record a payment", "eine Zahlung erfassen"),
        "beleg_data.correct" => ("correct the Belegdaten", "die Belegdaten korrigieren"),
        "cash_book.enter" => ("make an entry in the Kassenbuch", "einen Eintrag ins Kassenbuch machen"),
        "business_partner.create" => ("create a Geschäftspartner", "einen Geschäftspartner anlegen"),
        "open_item.write_off_remainder" => ("waive the rest for good", "den Rest endgültig erlassen"),
        "receivable.write_off" => ("write off the Forderung", "die Forderung ausbuchen"),
        "exchange_rate.record" => ("record the exchange rate", "den Umrechnungskurs erfassen"),
        _ => ("run an action", "eine Aktion ausführen"),
    };
    sp.pick(en, de)
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "Automatisierungsregel")]
pub struct Regel {
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    #[serde(flatten)]
    pub regel: RegelDaten,
    pub satz: String,
    /// The action in words ("den Beleg buchen"), never the Command name.
    pub dann: String,
    #[serde(rename = "active")]
    pub aktiv: bool,
    /// null, von_hand or schleife.
    #[serde(rename = "paused_reason")]
    pub pausiert_grund: Option<String>,
    // Internal: `downgrade`
    /// Why the Regel is paused by the installation (`downgrade`), else null. The Regel is unchanged
    /// and `aktiv` is false; `automation.resume` switches it on again.
    #[serde(rename = "paused_by")]
    pub pausiert_durch: Option<String>,
    pub pruefsumme: String,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    #[serde(rename = "changed_at")]
    pub geaendert_am: DateTime<Utc>,
}

pub(crate) type Row = (
    Uuid,
    String,
    String,
    String,
    Option<Value>,
    Value,
    bool,
    Option<String>,
    Option<String>,
    DateTime<Utc>,
    DateTime<Utc>,
);

pub(crate) const SPALTEN_SQL: &str =
    "id, name, art, ausloeser, bedingung, aktion, aktiv, pausiert_grund, pausiert_durch, erstellt_am, geaendert_am";

pub(crate) fn aus_zeile(r: Row, sp: Sprache) -> Result<Regel, Error> {
    let (
        regel_id,
        name,
        art,
        ausloeser,
        bedingung,
        aktion,
        aktiv,
        pausiert_grund,
        pausiert_durch,
        erstellt_am,
        geaendert_am,
    ) = r;
    let intern = |e: serde_json::Error| Error::new(Code::Internal, e.to_string());
    let regel = RegelDaten {
        name,
        art: serde_json::from_value(Value::String(art)).map_err(intern)?,
        ausloeser,
        bedingung: bedingung.map(serde_json::from_value).transpose().map_err(intern)?,
        aktion: serde_json::from_value(aktion).map_err(intern)?,
    };
    Ok(Regel {
        regel_id,
        satz: regel.satz(sp),
        dann: aktion_wort(&regel.aktion.command, sp).into(),
        pruefsumme: regel.pruefsumme(),
        regel,
        aktiv,
        pausiert_grund,
        pausiert_durch,
        erstellt_am,
        geaendert_am,
    })
}

pub(crate) async fn lesen(ctx: &mut Ctx, id: Uuid) -> Result<Regel, Error> {
    let r: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select {SPALTEN_SQL} from regel where id = $1"
    )))
    .bind(id)
    .fetch_optional(ctx.db())
    .await?;
    aus_zeile(
        r.ok_or_else(|| Error::new(Code::NotFound, "no such Regel").de("Diese Regel gibt es nicht."))?,
        ctx.sprache,
    )
}

/// A team member sets up only what they could run themselves: the Regel acts later as a Regel,
/// past the member's rights ("Sieht Lohn", Freigabe, Verwalten).
async fn im_rahmen(ctx: &mut Ctx, r: &RegelDaten) -> Result<(), Error> {
    let registry = ctx.registry.clone();
    match registry.get(&r.aktion.command) {
        Some(e) => decuma_mandant::richtlinie::im_rahmen(ctx, e, &r.aktion.payload).await,
        None => Ok(()),
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RegelAnlegenPayload")]
#[serde(deny_unknown_fields)]
pub struct AnlegenPayload {
    #[serde(rename = "rule")]
    pub regel: RegelDaten,
}

pub struct Anlegen;

impl Command for Anlegen {
    const NAME: &'static str = "rule.create";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str = "Create a Regel (trigger, condition, action); it is off until rule.activate.";
    type Payload = AnlegenPayload;
    type Output = Regel;
    async fn replayed(out: Value, ctx: &mut Ctx) -> Result<Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnvorlagen(ctx, out).await
    }
    async fn handle(p: AnlegenPayload, ctx: &mut Ctx) -> Result<Regel, Error> {
        p.regel.pruefen(&ctx.registry.clone())?;
        crate::schluessel_klasse(ctx, p.regel.klasse(&ctx.registry.clone())).await?;
        im_rahmen(ctx, &p.regel).await?;
        // It acts later within the rights of who created it (and who changes it).
        let ersteller = decuma_mandant::richtlinie::handelnder(ctx).await?;
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into regel (mandant_id, id, name, art, ausloeser, bedingung, aktion, aktiv, erstellt_am, geaendert_am, erstellt_von)
             values ($1, $2, $3, $4, $5, $6, $7, false, $8, $8, $9)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(&p.regel.name)
        .bind(p.regel.art.as_str())
        .bind(&p.regel.ausloeser)
        .bind(p.regel.bedingung.as_ref().map(|b| json!(b)))
        .bind(json!(p.regel.aktion))
        .bind(ctx.now)
        .bind(ersteller)
        .execute(ctx.db())
        .await?;
        ausgabe(ctx, id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RegelAendernPayload")]
#[serde(deny_unknown_fields)]
pub struct AendernPayload {
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    #[serde(rename = "rule")]
    pub regel: RegelDaten,
}

pub struct Aendern;

impl Command for Aendern {
    const NAME: &'static str = "rule.update";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str =
        "Change a Regel; one paused by the loop limit may be switched on again afterwards.";
    type Payload = AendernPayload;
    type Output = Regel;
    async fn replayed(out: Value, ctx: &mut Ctx) -> Result<Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnvorlagen(ctx, out).await
    }
    async fn handle(p: AendernPayload, ctx: &mut Ctx) -> Result<Regel, Error> {
        let alt = lesen(ctx, p.regel_id).await?;
        p.regel.pruefen(&ctx.registry.clone())?;
        crate::schluessel_klasse(ctx, p.regel.klasse(&ctx.registry.clone())).await?;
        im_rahmen(ctx, &p.regel).await?;
        // Whoever changes what it does (action or condition) becomes a co-owner: it acts with the
        // lesser rights. A new name or trigger leaves the owners as they are.
        let geaendert_von = if json!(alt.regel.aktion) != json!(p.regel.aktion)
            || json!(alt.regel.bedingung) != json!(p.regel.bedingung)
        {
            decuma_mandant::richtlinie::handelnder(ctx).await?
        } else {
            None
        };
        sqlx::query(
            "update regel set name = $2, art = $3, ausloeser = $4, bedingung = $5, aktion = $6, geaendert_am = $7,
               geaendert_von = coalesce($8, geaendert_von),
               pausiert_grund = case when pausiert_grund = 'schleife' then 'von_hand' else pausiert_grund end
             where id = $1",
        )
        .bind(p.regel_id)
        .bind(&p.regel.name)
        .bind(p.regel.art.as_str())
        .bind(&p.regel.ausloeser)
        .bind(p.regel.bedingung.as_ref().map(|b| json!(b)))
        .bind(json!(p.regel.aktion))
        .bind(ctx.now)
        .bind(geaendert_von)
        .execute(ctx.db())
        .await?;
        ausgabe(ctx, p.regel_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AktivierenPayload {
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    /// The `pruefsumme` rule.test returned for the definition as it stands.
    #[serde(default)]
    pub pruefsumme: Option<String>,
}

pub struct Aktivieren;

impl Command for Aktivieren {
    const NAME: &'static str = "rule.activate";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const DESCRIPTION: &'static str =
        "Switch a Regel on; warns regel_ungetestet without a test run of its current definition.";
    type Payload = AktivierenPayload;
    type Output = Regel;
    async fn replayed(out: Value, ctx: &mut Ctx) -> Result<Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnvorlagen(ctx, out).await
    }
    async fn handle(p: AktivierenPayload, ctx: &mut Ctx) -> Result<Regel, Error> {
        let r = lesen(ctx, p.regel_id).await?;
        crate::schluessel_klasse(ctx, r.regel.klasse(&ctx.registry.clone())).await?;
        im_rahmen(ctx, &r.regel).await?;
        if r.pausiert_grund.as_deref() == Some("schleife") {
            return Err(Error::new(
                Code::Conflict,
                "the Regel reached the loop limit: its action triggers it again",
            )
            .de("Die Regel hat die Schleifengrenze erreicht: ihre Aktion löst sie selbst wieder aus.")
            .next("Edit the Regel (rule.update) so that it does not trigger itself.")
            .next_de("Regel bearbeiten"));
        }
        if p.pruefsumme.as_deref() != Some(r.pruefsumme.as_str()) {
            ctx.warn(
                "rule_untested",
                "The Regel is on without a test run of its current definition (rule.test).",
                "Die Regel ist an, ohne dass ihre aktuelle Fassung getestet wurde (Testlauf).",
            );
        }
        if crate::ruecknahme::unveraendert(ctx, p.regel_id).await? {
            ctx.warn(
                "rule_unchanged_after_rollback",
                "The Regel is on again unchanged since its Rücknahme; it acts as before.",
                "Die Regel ist seit ihrer Rücknahme unverändert wieder an; sie handelt wie vorher.",
            );
        }
        sqlx::query("update regel set aktiv = true, pausiert_grund = null, pausiert_durch = null, pausiert_durch_am = null, geaendert_am = $2 where id = $1")
            .bind(p.regel_id)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        ausgabe(ctx, p.regel_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RegelPausierenPayload")]
#[serde(deny_unknown_fields)]
pub struct PausierenPayload {
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    /// Set by the engine (the installation) when the Regel reached the loop limit.
    #[serde(default)]
    pub schleife: bool,
}

pub struct Pausieren;

impl Command for Pausieren {
    const NAME: &'static str = "rule.pause";
    const FREIGABEKLASSE: Option<decuma_commands::Freigabeklasse> =
        Some(decuma_commands::Freigabeklasse::Administration);
    const ANHALTEN: bool = true;
    const DESCRIPTION: &'static str = "Pause a Regel: it issues nothing until switched on again.";
    type Payload = PausierenPayload;
    type Output = Regel;
    async fn replayed(out: Value, ctx: &mut Ctx) -> Result<Value, Error> {
        decuma_mandant::richtlinie::ohne_lohnvorlagen(ctx, out).await
    }
    async fn handle(p: PausierenPayload, ctx: &mut Ctx) -> Result<Regel, Error> {
        let r = lesen(ctx, p.regel_id).await?;
        let schleife = p.schleife && matches!(ctx.actor, Actor::System { .. });
        let grund = if schleife { "schleife" } else { "von_hand" };
        sqlx::query("update regel set aktiv = false, pausiert_grund = $2, pausiert_durch = null, pausiert_durch_am = null, geaendert_am = $3 where id = $1")
            .bind(p.regel_id)
            .bind(grund)
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        ctx.emit(
            "rule.paused",
            json!({ "regel_id": p.regel_id, "name": r.regel.name, "grund": grund }),
        );
        ausgabe(ctx, p.regel_id).await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RegelId {
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
}

pub struct Lesen;

impl Command for Lesen {
    const NAME: &'static str = "rule.get";
    const DESCRIPTION: &'static str = "One Regel with its sentence, state and JSON definition.";
    const KIND: Kind = Kind::Query;
    type Payload = RegelId;
    type Output = Regel;
    async fn handle(p: RegelId, ctx: &mut Ctx) -> Result<Regel, Error> {
        ausgabe(ctx, p.regel_id).await
    }
}

/// The payload template of a payroll Regel is payroll ("Sieht Lohn", as history.get), as is one
/// that names a payroll row.
async fn ohne_lohnvorlagen(ctx: &mut Ctx, r: &mut [Regel]) -> Result<(), Error> {
    if !decuma_mandant::richtlinie::sieht_lohn(ctx).await? {
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        for x in r.iter_mut().filter(|x| {
            decuma_mandant::richtlinie::lohnvorlage(&x.regel.aktion.command, &x.regel.aktion.payload, &verborgen)
        }) {
            x.regel.aktion.payload = Value::Null;
        }
    }
    Ok(())
}

/// Whether a Regel is payroll to the Actor of the context: without "Sieht Lohn", its action is a
/// payroll Command or names a payroll row.
pub(crate) async fn lohn_verwehrt(ctx: &mut Ctx, r: &RegelDaten) -> Result<bool, Error> {
    if decuma_mandant::richtlinie::sieht_lohn(ctx).await? {
        return Ok(false);
    }
    let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
    Ok(decuma_mandant::richtlinie::lohnvorlage(
        &r.aktion.command,
        &r.aktion.payload,
        &verborgen,
    ))
}

/// A Regel as every query and Command answers it.
async fn ausgabe(ctx: &mut Ctx, id: Uuid) -> Result<Regel, Error> {
    let mut r = vec![lesen(ctx, id).await?];
    ohne_lohnvorlagen(ctx, &mut r).await?;
    Ok(r.remove(0))
}

const LISTE: Spalten = Spalten {
    text: &["name", "satz"],
    datum: None,
    kategorien: &["kind", "active"],
    sortierbar: &["name", "changed_at"],
    csv: None,
};

pub struct RegelListe;

impl Command for RegelListe {
    const NAME: &'static str = "rule.list";
    const DESCRIPTION: &'static str = "The Regeln of the Mandant.";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&LISTE);
    type Payload = Listenabfrage;
    type Output = Liste<Regel>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Regel>, Error> {
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select {SPALTEN_SQL} from regel order by erstellt_am"
        )))
        .fetch_all(ctx.db())
        .await?;
        let sp = ctx.sprache;
        let mut r = rows
            .into_iter()
            .map(|r| aus_zeile(r, sp))
            .collect::<Result<Vec<_>, _>>()?;
        ohne_lohnvorlagen(ctx, &mut r).await?;
        q.anwenden(r, &LISTE)
    }
}

// ---------- test run ----------

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "RegelFall")]
pub struct Fall {
    pub event_id: Uuid,
    pub at: DateTime<Utc>,
    #[serde(rename = "type")]
    pub typ: String,
    #[serde(rename = "action")]
    pub aktion: Aktion,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Testlauf {
    pub pruefsumme: String,
    /// Events of the trigger type in the last 90 days.
    #[serde(rename = "events")]
    pub ereignisse: usize,
    #[serde(rename = "hits")]
    pub treffer: usize,
    /// At most 20.
    pub faelle: Vec<Fall>,
    #[serde(rename = "warnings")]
    pub warnungen: Vec<decuma_commands::Warnung>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TestenPayload {
    #[serde(rename = "rule")]
    pub regel: RegelDaten,
}

/// More hits in 90 days than this warn `regel_greift_sehr_oft`.
pub const SEHR_OFT: usize = 30;

pub struct Testen;

impl Command for Testen {
    const NAME: &'static str = "rule.test";
    const DESCRIPTION: &'static str = "Test a Regel as it stands in the editor, saved or not, against the Events of the last 90 days: how often it would have applied and what it would have done. Changes nothing.";
    const KIND: Kind = Kind::Query;
    type Payload = TestenPayload;
    type Output = Testlauf;
    async fn handle(p: TestenPayload, ctx: &mut Ctx) -> Result<Testlauf, Error> {
        let typ = p.regel.pruefen(&ctx.registry.clone())?;
        let events: Vec<(Uuid, DateTime<Utc>, Value)> =
            sqlx::query_as("select id, at, payload from event where type = $1 and at >= $2 order by seq")
                .bind(&p.regel.ausloeser)
                .bind(ctx.now - Duration::days(90))
                .fetch_all(ctx.db())
                .await?;
        // An Event naming a payroll row or a bank statement (its Belegdaten are the values of the
        // Event) only with "Sieht Lohn" (the filter of every read).
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let auszuege = decuma_mandant::richtlinie::auszuege_verborgen(ctx).await?;
        let events: Vec<_> = events
            .into_iter()
            .filter(|e| {
                !decuma_mandant::richtlinie::nennt(&e.2, &verborgen)
                    && !decuma_mandant::richtlinie::nennt_auszug(&e.2, &auszuege)
            })
            .collect();
        let andere: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select {SPALTEN_SQL} from regel where aktiv and ausloeser = $1"
        )))
        .bind(&p.regel.ausloeser)
        .fetch_all(ctx.db())
        .await?;
        let sp = ctx.sprache;
        let andere = andere
            .into_iter()
            .map(|r| aus_zeile(r, sp))
            .collect::<Result<Vec<_>, _>>()?;
        let mut faelle = vec![];
        let mut treffer = 0;
        let mut ueberschneidung: Option<String> = None;
        for (event_id, at, payload) in &events {
            let w = ereignisse::werte(ctx.db(), typ, payload).await?;
            if !p.regel.gilt(typ, &w) {
                continue;
            }
            treffer += 1;
            if ueberschneidung.is_none()
                && let Some(o) = andere
                    .iter()
                    .find(|o| o.pruefsumme != p.regel.pruefsumme() && o.regel.gilt(typ, &w))
            {
                ueberschneidung = Some(o.regel.name.clone());
            }
            if faelle.len() < 20 {
                faelle.push(Fall {
                    event_id: *event_id,
                    at: *at,
                    typ: p.regel.ausloeser.clone(),
                    aktion: Aktion {
                        command: p.regel.aktion.command.clone(),
                        payload: einsetzen(&p.regel.aktion.payload, &w),
                    },
                });
            }
        }
        let s = ctx.sprache;
        let mut warnungen = vec![];
        let mut warn = |code: &str, en: String, de: String| {
            warnungen.push(decuma_commands::Warnung {
                code: code.into(),
                text: s.pick(&en, &de).into(),
                next_command: decuma_commands::named_command(&en).map(Into::into),
            })
        };
        if treffer == 0 {
            warn(
                "regel_haette_nie_gegriffen",
                format!(
                    "In the last 90 days the Regel would never have applied ({} Events).",
                    events.len()
                ),
                format!(
                    "In den letzten 90 Tagen hätte die Regel nie gegriffen ({} Ereignisse).",
                    events.len()
                ),
            );
        }
        if treffer > SEHR_OFT {
            warn(
                "regel_greift_sehr_oft",
                format!("The Regel would have applied {treffer} times in 90 days."),
                format!("Die Regel hätte in 90 Tagen {treffer}-mal gegriffen."),
            );
        }
        if let Some(n) = ueberschneidung {
            warn(
                "regel_ueberschneidet_sich",
                format!("The active Regel {n:?} has the same trigger and also matches these cases."),
                format!("Die aktive Regel {n:?} hat denselben Auslöser und greift auch bei diesen Fällen."),
            );
        }
        Ok(Testlauf {
            pruefsumme: p.regel.pruefsumme(),
            ereignisse: events.len(),
            treffer,
            faelle,
            warnungen,
        })
    }
}

// ---------- what a Regel did ----------

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "RegelObjekt")]
pub struct Objekt {
    pub buchung_id: Option<Uuid>,
    #[serde(rename = "case_id")]
    pub vorgang_id: Option<Uuid>,
    pub beleg_id: Option<Uuid>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Tat {
    pub at: DateTime<Utc>,
    pub command: String,
    /// The Command in words, in the language of the request.
    #[serde(rename = "action")]
    pub aktion: String,
    /// ok, or the code of the refusal.
    #[serde(rename = "result")]
    pub ergebnis: String,
    pub objekt: Objekt,
    /// The entry in the Command-Log (null for a refused attempt).
    pub seq: Option<i64>,
    pub detail: Option<String>,
}

fn id_in(v: &Value, k: &str) -> Option<Uuid> {
    v.get(k).and_then(Value::as_str).and_then(|s| s.parse().ok())
}

pub struct Verlauf;

impl Command for Verlauf {
    const NAME: &'static str = "rule.history";
    const DESCRIPTION: &'static str = "Every Command a Regel issued (from the Command-Log, also those a person confirmed) or tried (attempts), newest first. A Buchung in it is corrected one at a time with buchung.correct or buchung.storno.";
    const KIND: Kind = Kind::Query;
    type Payload = RegelId;
    type Output = Vec<Tat>;
    async fn handle(p: RegelId, ctx: &mut Ctx) -> Result<Vec<Tat>, Error> {
        lesen(ctx, p.regel_id).await?;
        let muster = format!("Regel {}:%", p.regel_id);
        let log: Vec<(i64, DateTime<Utc>, String, Value, Value)> = sqlx::query_as(
            "select seq, at, command, result, payload from command_log
             where (actor->>'kind' = 'regel' and actor->>'id' = $1) or begruendung like $2",
        )
        .bind(p.regel_id.to_string())
        .bind(&muster)
        .fetch_all(ctx.db())
        .await?;
        let versuche: Vec<(DateTime<Utc>, String, String, String, Value)> = sqlx::query_as(
            "select at, command, code, case when $2 then coalesce(message_de, message) else message end, payload from command_attempt
             where actor->>'kind' = 'regel' and actor->>'id' = $1",
        )
        .bind(p.regel_id.to_string())
        .bind(ctx.sprache == Sprache::De)
        .fetch_all(ctx.db())
        .await?;
        // A payroll entry and one naming a payroll row only with "Sieht Lohn" (as history.list).
        let lohn = decuma_mandant::richtlinie::sieht_lohn(ctx).await?;
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        let darf = |c: &str, v: &Value| {
            (lohn || !decuma_mandant::richtlinie::ist_lohn(c)) && !decuma_mandant::richtlinie::nennt(v, &verborgen)
        };
        let mut out: Vec<Tat> = log
            .into_iter()
            .filter(|(_, _, c, r, p)| {
                !c.starts_with("confirmation.") && !c.starts_with("rule.") && darf(c, r) && darf(c, p)
            })
            .map(|(seq, at, command, r, _)| Tat {
                at,
                aktion: aktion_wort(&command, ctx.sprache).into(),
                command,
                ergebnis: "ok".into(),
                objekt: Objekt {
                    buchung_id: id_in(&r, "buchung_id"),
                    vorgang_id: id_in(&r, "vorgang_id"),
                    beleg_id: id_in(&r, "beleg_id"),
                },
                seq: Some(seq),
                detail: None,
            })
            .chain(
                versuche
                    .into_iter()
                    .filter(|v| darf(&v.1, &v.4))
                    .map(|(at, command, code, message, _)| Tat {
                        at,
                        aktion: aktion_wort(&command, ctx.sprache).into(),
                        command,
                        ergebnis: code,
                        objekt: Objekt {
                            buchung_id: None,
                            vorgang_id: None,
                            beleg_id: None,
                        },
                        seq: None,
                        detail: Some(message),
                    }),
            )
            .collect();
        out.sort_by(|a, b| b.at.cmp(&a.at).then(b.seq.cmp(&a.seq)));
        Ok(out)
    }
}

// ---------- drafts ----------

#[derive(Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RegelVorgangId")]
#[serde(deny_unknown_fields)]
pub struct VorgangId {
    #[serde(rename = "case_id")]
    pub vorgang_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Entwurf {
    #[serde(rename = "rule")]
    pub regel: RegelDaten,
    pub satz: String,
}

fn kein_entwurf(en: &str, de: &str) -> Error {
    Error::new(Code::Validation, en)
        .de(de)
        .next("Book the Vorgang first, with one Kategorie.")
        .next_de("Buche den Vorgang zuerst, mit einer Kategorie.")
}

/// "Immer so behandeln": the Kontierungsregel a booked Vorgang suggests.
pub struct EntwurfAusVorgang;

impl Command for EntwurfAusVorgang {
    const NAME: &'static str = "rule.draft_from_case";
    const DESCRIPTION: &'static str = "The Kontierungsregel a booked case suggests (\"Immer so behandeln\"): condition Aussteller and an amount range, action the capture with its Kategorie. Send it to rule.create.";
    const KIND: Kind = Kind::Query;
    type Payload = VorgangId;
    type Output = Entwurf;
    async fn handle(p: VorgangId, ctx: &mut Ctx) -> Result<Entwurf, Error> {
        let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
        if verborgen.contains_key(&p.vorgang_id) {
            return Err(Error::new(Code::NotFound, "no such case").de("Diesen Vorgang gibt es nicht."));
        }
        let erfassung: Option<Value> = sqlx::query_scalar(
            "select b.erfassung from buchung b where b.vorgang_id = $1 and b.erfassung is not null
               and b.storno_von is null and not exists (select 1 from buchung s where s.storno_von = b.id)
               and not b.id = any($2)
             order by b.nummer desc limit 1",
        )
        .bind(p.vorgang_id)
        .bind(verborgen.keys().copied().collect::<Vec<Uuid>>())
        .fetch_optional(ctx.db())
        .await?
        .flatten();
        let Some(e) = erfassung else {
            return Err(kein_entwurf(
                "the Vorgang has no booked capture",
                "Der Vorgang hat keine gebuchte Erfassung.",
            ));
        };
        let d = &e["belegdaten"];
        let zeilen = d["rows"].as_array().cloned().unwrap_or_default();
        let kategorien: std::collections::BTreeSet<_> = zeilen.iter().filter_map(|z| z["category"].as_str()).collect();
        if kategorien.len() != 1 || zeilen.len() != 1 {
            return Err(kein_entwurf(
                "a Kontierungsregel is drafted from a capture with one line and one Kategorie",
                "Eine Kontierungsregel entsteht aus einer Erfassung mit einer Zeile und einer Kategorie.",
            ));
        }
        let z = &zeilen[0];
        let brutto: Option<rust_decimal::Decimal> = d["brutto"]
            .as_str()
            .or(z["brutto"].as_str())
            .and_then(|b| b.parse().ok());
        // Captures stored before the English names hold `aussteller`.
        let aussteller = d["issuer"].as_str().or(d["aussteller"].as_str()).unwrap_or_default();
        if aussteller.is_empty() {
            return Err(kein_entwurf(
                "the capture names no Aussteller",
                "Die Erfassung nennt keinen Aussteller.",
            ));
        }
        let mut bed = vec![Bedingung::Vergleich {
            feld: "aussteller".into(),
            op: Op::Enthaelt,
            wert: aussteller.into(),
        }];
        if let Some(b) = brutto {
            bed.push(Bedingung::Vergleich {
                feld: "brutto".into(),
                op: Op::GroesserGleich,
                wert: (b / rust_decimal::Decimal::TWO).round_dp(2).to_string().into(),
            });
            bed.push(Bedingung::Vergleich {
                feld: "brutto".into(),
                op: Op::KleinerGleich,
                wert: (b * rust_decimal::Decimal::TWO).round_dp(2).to_string().into(),
            });
        }
        let mut zeile = json!({ "category": z["category"], "brutto": "{{brutto}}" });
        if !z["steuersatz"].is_null() {
            zeile["steuersatz"] = z["steuersatz"].clone();
        }
        let mut belegdaten = json!({
            "issuer": "{{aussteller}}",
            "belegdatum": "{{belegdatum}}",
            "rechnungsnummer": "{{rechnungsnummer}}",
            "brutto": "{{brutto}}",
            "rows": [zeile],
        });
        if !d["leistungsdatum"].is_null() {
            belegdaten["leistungsdatum"] = "{{leistungsdatum}}".into();
        }
        let mut payload = json!({ "case_id": "{{vorgang_id}}", "beleg_id": "{{beleg_id}}", "belegdaten": belegdaten });
        if !e["paid"].is_null() {
            payload["paid"] = e["paid"].clone();
        }
        let regel = RegelDaten {
            name: format!("Kontierung {aussteller}"),
            art: Art::Kontierungsregel,
            ausloeser: "case.ready".into(),
            bedingung: Some(Bedingung::Alle { alle: bed }),
            aktion: Aktion {
                command: "buchung.record".into(),
                payload,
            },
        };
        Ok(Entwurf {
            satz: regel.satz(ctx.sprache),
            regel,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Vorlage {
    #[serde(rename = "template")]
    pub vorlage: String,
    #[serde(rename = "rule")]
    pub regel: RegelDaten,
    pub satz: String,
}

pub use decuma_commands::chain::Leer;

/// The shipped Regeln: created with rule.create, off until switched on.
pub struct Vorlagen;

impl Command for Vorlagen {
    const NAME: &'static str = "rule.templates";
    const DESCRIPTION: &'static str = "The shipped Regeln, to create with rule.create; each off until switched on.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Vorlage>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Vorlage>, Error> {
        let regel = RegelDaten {
            name: "Passende Bankumsätze zuordnen".into(),
            art: Art::Automatisierung,
            ausloeser: "bank_transaction.received".into(),
            bedingung: None,
            aktion: Aktion {
                command: "bank_transaction.assign_matching".into(),
                payload: json!({ "bank_account_id": "{{bankkonto_id}}" }),
            },
        };
        // The Kleindifferenz of an own Forderung (verdict 5b): waived at the payment, in its period.
        let klein = RegelDaten {
            name: "Kleindifferenzen eigener Forderungen erlassen".into(),
            art: Art::Automatisierung,
            ausloeser: "open_item.remainder_open".into(),
            bedingung: None,
            aktion: Aktion {
                command: "open_item.write_off_remainder".into(),
                payload: json!({ "open_item_id": "{{posten_id}}", "date": "{{datum}}" }),
            },
        };
        Ok(vec![
            Vorlage {
                vorlage: "bankumsatz_passt_zuordnen".into(),
                satz: regel.satz(ctx.sprache),
                regel,
            },
            Vorlage {
                vorlage: "kleindifferenz_erlassen".into(),
                satz: klein.satz(ctx.sprache),
                regel: klein,
            },
        ])
    }
}

// ---------- pending confirmations ----------

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[schemars(rename = "RegelVormerkenPayload")]
#[serde(deny_unknown_fields)]
pub struct VormerkenPayload {
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    pub command: String,
    pub payload: Value,
    #[serde(rename = "rationale")]
    pub begruendung: String,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct BestaetigungId {
    pub bestaetigung_id: Option<Uuid>,
}

/// The engine records a Command the policy did not allow alone (the installation only).
pub struct Vormerken;

impl Command for Vormerken {
    const NAME: &'static str = "confirmation.stage";
    const RUN_BY: decuma_commands::RunBy = decuma_commands::RunBy::Installation;
    const DESCRIPTION: &'static str =
        "Record a Command of a Regel that needs a person's confirmation (the Regel engine only).";
    type Payload = VormerkenPayload;
    type Output = BestaetigungId;
    async fn handle(p: VormerkenPayload, ctx: &mut Ctx) -> Result<BestaetigungId, Error> {
        if !matches!(ctx.actor, Actor::System { .. }) {
            return Err(
                Error::new(Code::NotAllowed, "only the Regel engine records confirmations")
                    .de("Bestätigungen legt nur die Regel-Engine an."),
            );
        }
        let id: Option<Uuid> = sqlx::query_scalar(
            "insert into bestaetigung (mandant_id, id, regel_id, command, payload, begruendung, zustand, erstellt_am)
             values ($1, $2, $3, $4, $5, $6, 'offen', $7) on conflict (begruendung) do nothing returning id",
        )
        .bind(ctx.target.id())
        .bind(Uuid::new_v4())
        .bind(p.regel_id)
        .bind(&p.command)
        .bind(&p.payload)
        .bind(&p.begruendung)
        .bind(ctx.now)
        .fetch_optional(ctx.db())
        .await?;
        Ok(BestaetigungId { bestaetigung_id: id })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Bestaetigung {
    pub bestaetigung_id: Uuid,
    #[serde(rename = "rule_id")]
    pub regel_id: Uuid,
    #[serde(rename = "rule_name")]
    pub regel_name: String,
    pub command: String,
    pub payload: Value,
    pub satz: String,
    #[serde(rename = "state")]
    pub zustand: String,
    #[serde(rename = "created_at")]
    pub erstellt_am: DateTime<Utc>,
    #[serde(rename = "decided_at")]
    pub entschieden_am: Option<DateTime<Utc>>,
}

const B_SPALTEN: Spalten = Spalten {
    text: &["rule_name", "command"],
    datum: Some("created_at"),
    kategorien: &["state"],
    sortierbar: &["created_at"],
    csv: None,
};

type BRow = (
    Uuid,
    Uuid,
    String,
    String,
    Value,
    String,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

async fn bestaetigungen(ctx: &mut Ctx, id: Option<Uuid>) -> Result<Vec<Bestaetigung>, Error> {
    let sp = ctx.sprache;
    let rows: Vec<BRow> = sqlx::query_as(
        "select b.id, b.regel_id, r.name, b.command, b.payload, b.zustand, b.erstellt_am, b.entschieden_am
         from bestaetigung b join regel r on r.id = b.regel_id
         where $1::uuid is null or b.id = $1 order by b.erstellt_am desc",
    )
    .bind(id)
    .fetch_all(ctx.db())
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(bestaetigung_id, regel_id, regel_name, command, payload, zustand, erstellt_am, entschieden_am)| {
                Bestaetigung {
                    satz: match sp {
                        Sprache::De => format!("Regel \"{regel_name}\" möchte {}.", aktion_wort(&command, sp)),
                        Sprache::En => format!("Regel \"{regel_name}\" wants to {}.", aktion_wort(&command, sp)),
                    },
                    bestaetigung_id,
                    regel_id,
                    regel_name,
                    command,
                    payload,
                    zustand,
                    erstellt_am,
                    entschieden_am,
                }
            },
        )
        .collect())
}

pub struct BestaetigungListe;

impl Command for BestaetigungListe {
    const NAME: &'static str = "confirmation.list";
    const DESCRIPTION: &'static str =
        "Commands of Regeln that wait for a person's confirmation (\"Zu erledigen\": filter state offen).";
    const KIND: Kind = Kind::Query;
    const COLUMNS: Option<&'static decuma_commands::liste::Spalten> = Some(&B_SPALTEN);
    type Payload = Listenabfrage;
    type Output = Liste<Bestaetigung>;
    async fn handle(q: Listenabfrage, ctx: &mut Ctx) -> Result<Liste<Bestaetigung>, Error> {
        let mut b = bestaetigungen(ctx, None).await?;
        if !decuma_mandant::richtlinie::sieht_lohn(ctx).await? {
            let verborgen = decuma_mandant::richtlinie::lohn_verborgen(ctx).await?;
            for x in b
                .iter_mut()
                .filter(|x| decuma_mandant::richtlinie::lohnvorlage(&x.command, &x.payload, &verborgen))
            {
                x.payload = Value::Null;
            }
        }
        q.anwenden(b, &B_SPALTEN)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BestaetigungPayload {
    pub bestaetigung_id: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
#[schemars(rename = "RegelEntschieden")]
pub struct Entschieden {
    pub bestaetigung_id: Uuid,
    #[serde(rename = "state")]
    pub zustand: String,
    /// The result of the confirmed Command.
    #[serde(rename = "result")]
    pub ergebnis: Option<Value>,
}

async fn offene(ctx: &mut Ctx, id: Uuid) -> Result<Bestaetigung, Error> {
    let b = bestaetigungen(ctx, Some(id))
        .await?
        .pop()
        .ok_or_else(|| Error::new(Code::NotFound, "no such confirmation").de("Diese Bestätigung gibt es nicht."))?;
    if b.zustand != "offen" {
        return Err(Error::new(Code::Conflict, "this confirmation was decided already")
            .de("Darüber wurde schon entschieden.")
            .next("Read the list of open confirmations.")
            .next_de("Lies die offenen Bestätigungen."));
    }
    Ok(b)
}

async fn entscheiden(ctx: &mut Ctx, id: Uuid, zustand: &str) -> Result<(), Error> {
    sqlx::query("update bestaetigung set zustand = $2, entschieden_am = $3, entschieden_von = $4 where id = $1")
        .bind(id)
        .bind(zustand)
        .bind(ctx.now)
        .bind(json!(ctx.actor))
        .execute(ctx.db())
        .await?;
    Ok(())
}

pub struct Annehmen;

impl Command for Annehmen {
    const NAME: &'static str = "confirmation.accept";
    const DESCRIPTION: &'static str =
        "Confirm a Command of a Regel: it runs now with you as the one who confirmed and the Regel as origin.";
    const FUER_TEAM: bool = true;
    /// The confirmed Command's result may carry its own secret fields (a new key, a webhook
    /// secret); its own log entry holds it redacted, so this entry keeps it out entirely.
    const SECRET: &'static [&'static str] = &["result"];
    const BATCH: bool = true;
    type Payload = BestaetigungPayload;
    type Output = Entschieden;
    /// The Regel's capture of a case's proposal unchanged, or the unambiguous bank match, of one
    /// Regel as it is now; whoever may not run that Command hears nothing about its payload.
    async fn batch_check(p: BestaetigungPayload, ctx: &mut Ctx) -> Result<decuma_commands::batch::Checked, Error> {
        let b = offene(ctx, p.bestaetigung_id).await?;
        let registry = ctx.registry.clone();
        if let Some(e) = registry.get(&b.command) {
            decuma_mandant::richtlinie::im_rahmen(ctx, e, &b.payload).await?;
        }
        if !matches!(b.command.as_str(), "buchung.record" | "bank_transaction.assign") {
            return Err(decuma_commands::batch::excluded(
                "this confirmation is given on its own",
                "diese Bestätigung gibst du einzeln.",
            ));
        }
        ctx.batch_check_of(&b.command, b.payload).await?;
        let changed: DateTime<Utc> = sqlx::query_scalar("select geaendert_am from regel where id = $1")
            .bind(b.regel_id)
            .fetch_one(ctx.db())
            .await?;
        Ok(decuma_commands::batch::Checked {
            group: json!({ "rule_id": b.regel_id, "changed_at": changed, "command": b.command }),
            seen: None,
        })
    }
    async fn handle(p: BestaetigungPayload, ctx: &mut Ctx) -> Result<Entschieden, Error> {
        if !matches!(ctx.actor, Actor::Human { .. }) {
            return Err(Error::new(Code::NotAllowed, "only a person confirms").de("Bestätigen kann nur ein Mensch."));
        }
        let b = offene(ctx, p.bestaetigung_id).await?;
        let begruendung: String = sqlx::query_scalar("select begruendung from bestaetigung where id = $1")
            .bind(p.bestaetigung_id)
            .fetch_one(ctx.db())
            .await?;
        let origin = format!("{begruendung}; bestätigt");
        let ergebnis = ctx.ausfuehren(&b.command, b.payload.clone(), Some(&origin)).await?;
        entscheiden(ctx, p.bestaetigung_id, "angenommen").await?;
        Ok(Entschieden {
            bestaetigung_id: p.bestaetigung_id,
            zustand: "angenommen".into(),
            ergebnis: Some(ergebnis),
        })
    }
}

pub struct Ablehnen;

impl Command for Ablehnen {
    const NAME: &'static str = "confirmation.reject";
    const DESCRIPTION: &'static str = "Decline a Command of a Regel; nothing runs.";
    const FUER_TEAM: bool = true;
    const BATCH: bool = true;
    type Payload = BestaetigungPayload;
    type Output = Entschieden;
    async fn batch_check(_: BestaetigungPayload, _: &mut Ctx) -> Result<decuma_commands::batch::Checked, Error> {
        Ok(Default::default())
    }
    async fn handle(p: BestaetigungPayload, ctx: &mut Ctx) -> Result<Entschieden, Error> {
        if !matches!(ctx.actor, Actor::Human { .. }) {
            return Err(Error::new(Code::NotAllowed, "only a person declines").de("Ablehnen kann nur ein Mensch."));
        }
        offene(ctx, p.bestaetigung_id).await?;
        entscheiden(ctx, p.bestaetigung_id, "abgelehnt").await?;
        Ok(Entschieden {
            bestaetigung_id: p.bestaetigung_id,
            zustand: "abgelehnt".into(),
            ergebnis: None,
        })
    }
}

// ---------- engine ----------

/// The depth of an Event: read from the Begründung of the log entry that emitted it.
fn tiefe(begruendung: Option<&str>) -> i64 {
    begruendung
        .and_then(|b| b.split("Tiefe ").nth(1))
        .and_then(|t| t.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|t| t.parse().ok())
        .unwrap_or(0)
}

pub struct Engine {
    pub exec: Executor,
}

fn system() -> Actor {
    Actor::System { name: "regel".into() }
}

/// Whether the Beleg of an Event came by a mail whose sender is not authenticated: no Regel handles
/// it alone.
pub(crate) async fn absender_ungeprueft(db: &mut sqlx::PgConnection, payload: &Value) -> Result<bool, Error> {
    let Some(beleg) = id_in(payload, "beleg_id") else {
        return Ok(false);
    };
    Ok(sqlx::query_scalar(
        "select exists(select 1 from beleg b join email_nachricht e on e.einlieferung_id = b.einlieferung_id
           where b.id = $1 and not e.absender_geprueft)",
    )
    .bind(beleg)
    .fetch_one(db)
    .await?)
}

impl Engine {
    fn call(&self, actor: Actor, target: Target, name: &str, payload: Value, begruendung: String) -> Call {
        Call {
            actor,
            session: None,
            address: None,
            sprache: Sprache::De,
            target,
            name: name.into(),
            payload,
            idempotency_key: None,
            begruendung: Some(begruendung),
            origin: None,
        }
    }

    async fn verarbeiten(&self, event: &Event) -> Result<(), Error> {
        let Target::Mandant(_) = event.target else {
            return Ok(());
        };
        let Some(typ) = ereignisse::typ(&event.event_type) else {
            return Ok(());
        };
        let mut tx = decuma_commands::begin(&self.exec.pool, event.target).await?;
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select {SPALTEN_SQL} from regel where aktiv and ausloeser = $1 order by erstellt_am"
        )))
        .bind(&event.event_type)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            return Ok(());
        }
        // Events of a Rücknahme (its own and those of its Stornos, also when a person confirmed
        // it) are marked by their log entry; no Regel reacts to them.
        let quelle: Option<(Option<String>, bool)> = sqlx::query_as(
            "select l.begruendung, l.command = 'rule.roll_back' or exists(select 1 from bestaetigung b
               where l.command = 'confirmation.accept' and b.id::text = l.payload->>'bestaetigung_id'
                 and b.command = 'rule.roll_back')
             from command_log l join event e on e.log_seq = l.seq where e.id = $1",
        )
        .bind(event.id)
        .fetch_optional(&mut *tx)
        .await?;
        if quelle.as_ref().is_some_and(|q| q.1) {
            return Ok(());
        }
        let neu = tiefe(quelle.and_then(|q| q.0).as_deref()) + 1;
        let w = ereignisse::werte(&mut tx, typ, &event.payload).await?;
        // A bank statement's Belegdaten are no values for a Regel that acts without "Sieht Lohn".
        let auszug = decuma_mandant::richtlinie::nennt_auszug(
            &event.payload,
            &decuma_mandant::richtlinie::auszuege(&mut tx).await?,
        );
        let mut auftraege = vec![];
        for r in rows {
            let r = aus_zeile(r, Sprache::De)?;
            if !r.regel.gilt(typ, &w) {
                continue;
            }
            if auszug
                && !decuma_mandant::richtlinie::sieht_lohn_fuer(&mut tx, &Actor::Regel { id: r.regel_id }, event.target)
                    .await?
            {
                continue;
            }
            let b = format!("Regel {}: Event {}, Tiefe {neu}", r.regel_id, event.id);
            let schon: bool = sqlx::query_scalar(
                "select exists(select 1 from command_log where begruendung = $1)
                     or exists(select 1 from bestaetigung where begruendung = $1)
                     or exists(select 1 from command_attempt where begruendung = $1 and code <> 'needs_human')",
            )
            .bind(&b)
            .fetch_one(&mut *tx)
            .await?;
            if !schon {
                auftraege.push((r, b));
            }
        }
        // A Beleg from a sender whose mail is not authenticated (SPF/DKIM aligned by DMARC) is never
        // handled by a Regel alone: a spoofed invoice could be booked otherwise.
        let ungeprueft = absender_ungeprueft(&mut tx, &event.payload).await?;
        tx.rollback().await?;
        for (r, b) in auftraege {
            if neu > MAX_TIEFE {
                self.exec
                    .execute(self.call(
                        system(),
                        event.target,
                        "rule.pause",
                        json!({ "rule_id": r.regel_id, "schleife": true }),
                        format!("Regel {}: Schleifengrenze {MAX_TIEFE} erreicht", r.regel_id),
                    ))
                    .await?;
                continue;
            }
            let payload = einsetzen(&r.regel.aktion.payload, &w);
            let actor = Actor::Regel { id: r.regel_id };
            let res = if ungeprueft {
                Err(
                    decuma_commands::Error::new(Code::NeedsHuman, "the sender of the mail is not authenticated")
                        .de("Der Absender der E-Mail konnte nicht geprüft werden."),
                )
            } else {
                self.exec
                    .execute(self.call(actor, event.target, &r.regel.aktion.command, payload.clone(), b.clone()))
                    .await
            };
            match res {
                Err(e) if e.code == Code::NeedsHuman => {
                    self.exec
                        .execute(self.call(
                            system(),
                            event.target,
                            "confirmation.stage",
                            json!({ "rule_id": r.regel_id, "command": r.regel.aktion.command, "payload": payload, "rationale": b }),
                            b.clone(),
                        ))
                        .await?;
                }
                Err(e) if e.code == Code::Internal => return Err(e),
                // A refusal is in the attempts table and in rule.history.
                _ => {}
            }
        }
        Ok(())
    }
}

impl Consumer for Engine {
    fn name(&self) -> &'static str {
        "regel"
    }
    fn deliver<'a>(&'a self, event: &'a Event) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move { self.verarbeiten(event).await.map_err(|e| e.to_string()) })
    }
}

/// The field types of a trigger, for tests and callers outside this module.
pub fn felder(typ: &str) -> Option<&'static [(&'static str, Feldtyp)]> {
    ereignisse::typ(typ).map(|t| t.felder)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sentence of a Regel reads in the language of the request and never names a Command
    /// or a field key (D-262).
    #[test]
    fn regel_sentence_in_both_languages_without_command_names() {
        let r: RegelDaten = serde_json::from_value(json!({
            "name": "Telefon", "kind": "kontierungsregel", "trigger": "case.ready",
            "condition": { "all": [{ "feld": "aussteller", "op": "enthaelt", "wert": "Muster" },
                                    { "feld": "brutto", "op": "kleiner_gleich", "wert": "119.00" }] },
            "action": { "command": "buchung.record", "payload": {} }
        }))
        .unwrap();
        assert_eq!(
            r.satz(Sprache::De),
            "Wenn ein Beleg gelesen wurde und Aussteller enthält \"Muster\" und Bruttobetrag höchstens \"119,00\", dann den Beleg buchen."
        );
        assert_eq!(
            r.satz(Sprache::En),
            "When a Beleg was read and issuer contains \"Muster\" and gross amount at most \"119.00\", then book the Beleg."
        );
    }
}
