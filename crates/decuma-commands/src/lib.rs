//! The command layer: every change of state is a typed Command from one registry, executed in
//! one transaction with a policy check, recorded in the hash-chained Command-Log and followed by
//! Events in the outbox. Queries are defined the same way, without Freigabeklasse and log entry.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use decuma_core::{AccountId, Betrag, Clock, MandantId, Uuid};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};

pub mod area;
pub mod ask;
pub mod batch;
pub mod bedingung;
pub mod betrag;
pub mod bezeichnung;
pub mod chain;
pub mod export;
pub mod liste;
pub mod outbox;
pub mod runtime;
pub mod secret_store;
pub mod surface;
pub mod turn;
pub mod zeitzone;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How much consent a Command needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Freigabeklasse {
    LedgerWrite,
    Filing,
    Money,
    ExternalCommunication,
    // Internal: Work 1b
    /// The Rücknahme of a Regel: many Stornos in one Command. Its own row of the
    /// Freigaberichtlinie; an API-Schlüssel needs ledger_write for it.
    #[serde(rename = "bulk_correction")]
    Sammelkorrektur,
    // Internal: an Antrag, an Einspruch, the Fragebogen, a notification to a register; Verwaltung 1
    /// An Einreichung (an Antrag, an Einspruch, the Fragebogen, a notification to a register): its
    /// Freigabe and "eingereicht am". Its own row of the Freigaberichtlinie, open to an API-
    /// Schlüssel or the Agent, never to a Regel. Not a Meldung: the Freigabe of a Meldung stays a
    /// human's whatever this row says.
    #[serde(rename = "submission")]
    Einreichung,
    /// A decision on the facts of the books a person would otherwise take (the answer to a
    /// question, the asset choice of a line, the facts of a payment provider, the reconciliation of
    /// a tax payment filed elsewhere): granted to an API-Schlüssel by the Inhaber only, never to a
    /// Regel. No Command has it as its own class; the handler asks whether the key decides.
    Decision,
    // ADR 0052.
    /// Administration: master data, the Betriebe, the Bankkonten and their bank
    /// details, settings, Regeln, webhooks and inbound channels. No row of the Freigaberichtlinie:
    /// an API-Schlüssel with this class runs them, a Regel or the Agent asks, a team member needs
    /// Verwalten.
    Administration,
}

impl Freigabeklasse {
    /// The name a person or an agent reads in a text, never the code: the same words as the app's
    /// one list of classes (`klasse.*` in app/src/lib/strings.ts; a test keeps them equal).
    pub fn bezeichnung(self, sp: Sprache) -> &'static str {
        let (en, de) = match self {
            Freigabeklasse::LedgerWrite => ("Book", "Buchen"),
            Freigabeklasse::Filing => ("Transmit Meldungen", "Meldungen übermitteln"),
            Freigabeklasse::Money => ("Payment", "Zahlung"),
            Freigabeklasse::ExternalCommunication => ("External communication", "Kommunikation nach außen"),
            Freigabeklasse::Sammelkorrektur => ("Sammelkorrektur", "Sammelkorrektur"),
            Freigabeklasse::Einreichung => ("Einreichung", "Einreichung"),
            Freigabeklasse::Administration => ("Administration", "Verwaltung"),
            Freigabeklasse::Decision => ("Decide for the person", "Für die Person entscheiden"),
        };
        sp.pick(en, de)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Mandant,
    Account,
    /// Queries about the installation itself (feature flags); no Mandant or Account.
    Installation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Command,
    Query,
}

/// What a decision for the person a Command takes counts against the Mandant's amount limit
/// (`Command::DECISION_AMOUNT`, ADR 0061): the one declaration [`Ctx::decides_as_person`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionAmount {
    /// A sum of money: the payload's amount, or the one the handler names (`Ctx::decision_item`).
    /// Not known in euro, it counts as above the limit.
    Sum,
    /// No money moves or changes its period (closing questions of booked cases, a contract's
    /// terms): never above the limit.
    NoAmount,
    /// Major whatever the amount (the tax status): on the Mandant's list of major decisions by
    /// default; the Inhaber can take it off.
    Major,
}

/// Who executes a Command apart from what the policy decides, fixed in code (`Command::RUN_BY`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunBy {
    Anyone,
    /// A person of the Mandant: a program (API-Schlüssel, Regel, Agent) is always answered
    /// `needs_human` by the handler (the year lock, ADR 0042).
    Person,
    /// The installation's own consumers (Actor System) only.
    Installation,
    /// A decision on the facts of the books: a person of the Mandant, or an API-Schlüssel the
    /// Inhaber granted the class `decision` ([`Ctx::decides_as_person`]). The handler asks; one that
    /// never asks is refused after it ran, so a missing check fails closed.
    Decision,
}

impl RunBy {
    /// Whether this Actor can ever execute it: what the tool lists show.
    pub fn admits(self, actor: &Actor) -> bool {
        match self {
            RunBy::Anyone => true,
            RunBy::Person => matches!(actor, Actor::Human { .. }),
            RunBy::Decision => matches!(actor, Actor::Human { .. } | Actor::ApiSchluessel { .. }),
            RunBy::Installation => matches!(actor, Actor::System { .. }),
        }
    }
}

/// Who issues a Command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Actor {
    Human {
        account_id: AccountId,
    },
    ApiSchluessel {
        id: Uuid,
    },
    Regel {
        id: Uuid,
    },
    /// A program of the installation's agent runtime (ADR 0051). It acts for the Account
    /// `on_behalf_of` and holds exactly that Account's rights on the Mandant, "Sieht Lohn" included;
    /// without one it holds a team member's standard rights without "Sieht Lohn" (fails closed).
    /// `without_payroll` takes "Sieht Lohn" away from those rights and nothing else: for a run no
    /// person watches whose results every member of the Mandant sees.
    Agent {
        id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_behalf_of: Option<AccountId>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        without_payroll: bool,
    },
    /// A caller without credentials; admitted only to Commands and queries marked public.
    Anonymous,
    /// The installation itself: its scheduled jobs and the verified inbound webhooks of its
    /// providers. No REST credential ever yields it.
    System {
        name: String,
    },
}

impl Actor {
    pub fn kind(&self) -> &'static str {
        match self {
            Actor::Human { .. } => "human",
            Actor::ApiSchluessel { .. } => "api_schluessel",
            Actor::Regel { .. } => "regel",
            Actor::Agent { .. } => "agent",
            Actor::Anonymous => "anonymous",
            Actor::System { .. } => "system",
        }
    }
}

/// The Mandant or Account a call acts for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Mandant(MandantId),
    Account(AccountId),
    Installation,
}

impl Target {
    pub fn scope(self) -> Scope {
        match self {
            Target::Mandant(_) => Scope::Mandant,
            Target::Account(_) => Scope::Account,
            Target::Installation => Scope::Installation,
        }
    }
    pub fn id(self) -> Uuid {
        match self {
            Target::Mandant(m) => m.0,
            Target::Account(a) => a.0,
            Target::Installation => Uuid::nil(),
        }
    }
    /// Table prefix, id column and row-level security setting of this scope.
    pub(crate) fn sql(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Target::Mandant(_) => ("", "mandant_id", "decuma.mandant_id"),
            Target::Account(_) => ("account_", "account_id", "decuma.account_id"),
            Target::Installation => unreachable!("the installation has no chain, log or Events"),
        }
    }
    pub(crate) fn scope_name(self) -> &'static str {
        match self {
            Target::Mandant(_) => "mandant",
            Target::Account(_) => "account",
            Target::Installation => "installation",
        }
    }
}

/// Stable error codes; the REST, CLI and MCP surfaces map them one to one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    Validation,
    NotAuthenticated,
    NotAllowed,
    NeedsHuman,
    SecondFactorRequired,
    UnknownCommand,
    IdempotencyConflict,
    NotFound,
    Conflict,
    /// Another Command of the Mandant holds its turn, or all places of the installation for such work are
    /// taken: nothing was done, the same call goes through later. Never an answer to the call itself.
    Busy,
    Internal,
}

impl Code {
    /// Every code, for tests over all of them.
    pub const ALL: [Code; 11] = [
        Code::Validation,
        Code::NotAuthenticated,
        Code::NotAllowed,
        Code::NeedsHuman,
        Code::SecondFactorRequired,
        Code::UnknownCommand,
        Code::IdempotencyConflict,
        Code::NotFound,
        Code::Conflict,
        Code::Busy,
        Code::Internal,
    ];

    /// The default next step for a refusal with this code, in the caller's language.
    pub fn next_step(self, sprache: Sprache) -> &'static str {
        let (en, de) = match self {
            Code::Validation => (
                "Correct the payload as the detail says; the schema is in the OpenAPI document and in --help.",
                "Korrigiere die Eingabe, wie das Detail sagt; das Schema steht im OpenAPI-Dokument und in --help.",
            ),
            Code::NotAuthenticated => (
                "Sign in (decuma login, or session.sign_in) or give an API-Schlüssel as bearer token (DECUMA_API_KEY).",
                "Melde dich an (decuma login oder session.sign_in) oder gib einen API-Schlüssel als Bearer-Token an (DECUMA_API_KEY).",
            ),
            Code::NotAllowed => (
                "This Actor may not do this. Ask the Inhaber of the Mandant to do it or to widen your access.",
                "Das darfst du hier nicht. Bitte den Inhaber, es zu tun oder deinen Zugriff zu erweitern.",
            ),
            Code::NeedsHuman => (
                "Nothing was executed. Ask a human of the Mandant to confirm it, or the Inhaber to allow it in the Freigaberichtlinie.",
                "Nichts wurde ausgeführt. Bitte einen Menschen, es zu bestätigen, oder den Inhaber, es in der Freigaberichtlinie zu erlauben.",
            ),
            Code::SecondFactorRequired => (
                "Nothing was executed. Set up the second factor (account.second_factor.set_up, then account.second_factor.confirm; in the app: Konto > Du > Sicherheit), then repeat this.",
                "Nichts wurde ausgeführt. Richte den zweiten Faktor ein (in der App: Konto > Du > Sicherheit) und wiederhole das dann.",
            ),
            Code::UnknownCommand => (
                "List what exists with decuma --help, the OpenAPI document at /v1/openapi.json, or the MCP tool list.",
                "Sieh nach, was es gibt: decuma --help, das OpenAPI-Dokument unter /v1/openapi.json oder die Liste der MCP-Tools.",
            ),
            Code::IdempotencyConflict => (
                "Use a new idempotency key for a different payload, or repeat the first payload unchanged.",
                "Nimm für eine andere Eingabe einen neuen Idempotency-Key oder wiederhole die erste Eingabe unverändert.",
            ),
            Code::NotFound => (
                "Check the id and that you have access to it; list what you can see first.",
                "Prüfe die Id und deinen Zugriff darauf; lies zuerst die Liste dessen, was du sehen kannst.",
            ),
            Code::Conflict => (
                "Read the current state, then retry with a change that fits it.",
                "Lies den aktuellen Stand und versuche es dann mit einer Änderung, die dazu passt.",
            ),
            Code::Busy => (
                "Nothing was done. Try again in a few minutes with the same call.",
                "Es wurde nichts getan. Versuche es in ein paar Minuten noch einmal.",
            ),
            Code::Internal => (
                "Retry later; if it persists, report it to the operator of the installation.",
                "Versuche es später noch einmal; wenn es bleibt, melde es dem Betreiber der Installation.",
            ),
        };
        sprache.pick(en, de)
    }

    /// What is wrong and what to do next, for a person in the web app: in place of a text of the
    /// instance that names a header, a CLI command, a schema or a token ([`technisch`]).
    pub fn fuer_menschen(self, sprache: Sprache) -> (&'static str, &'static str) {
        let (en, de) = match self {
            Code::Validation => (
                ("Something in your input does not fit.", "Please check your input."),
                ("Etwas an deiner Eingabe passt nicht.", "Bitte prüfe deine Eingaben."),
            ),
            Code::NotAuthenticated => (
                ("You are not signed in.", "Please sign in again."),
                ("Du bist nicht angemeldet.", "Bitte melde dich neu an."),
            ),
            Code::UnknownCommand => (
                (
                    "This is not available here.",
                    "Reload the page; if it persists, contact support.",
                ),
                (
                    "Das gibt es hier nicht.",
                    "Lade die Seite neu; wenn es bleibt, melde dich beim Support.",
                ),
            ),
            Code::IdempotencyConflict => (
                (
                    "This was already sent with other values.",
                    "Reload the page and try again.",
                ),
                (
                    "Das wurde schon mit anderen Werten gesendet.",
                    "Lade die Seite neu und versuche es noch einmal.",
                ),
            ),
            Code::Internal => (
                ("Something went wrong on our side.", "Please try again later."),
                (
                    "Bei uns ist etwas schiefgelaufen.",
                    "Bitte versuche es später noch einmal.",
                ),
            ),
            _ => (
                ("This did not work.", self.next_step(Sprache::En)),
                ("Das hat nicht geklappt.", self.next_step(Sprache::De)),
            ),
        };
        match sprache {
            Sprache::De => de,
            Sprache::En => en,
        }
    }

    /// Nothing was decided: whoever works through a list, a queue or Events tries the same again, and
    /// never counts it as the answer.
    pub fn transient(self) -> bool {
        matches!(self, Code::Busy | Code::Internal)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Code::Validation => "validation",
            Code::NotAuthenticated => "not_authenticated",
            Code::NotAllowed => "not_allowed",
            Code::NeedsHuman => "needs_human",
            Code::SecondFactorRequired => "second_factor_required",
            Code::UnknownCommand => "unknown_command",
            Code::IdempotencyConflict => "idempotency_conflict",
            Code::NotFound => "not_found",
            Code::Conflict => "conflict",
            Code::Busy => "busy",
            Code::Internal => "internal",
        }
    }
}

/// The language of a caller: of `detail`, `next_step`, warnings and outgoing mail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Sprache {
    De,
    #[default]
    En,
}

/// The singular or plural form for a count: `plural(n, "Bankumsatz ist", "Bankumsätze sind")`.
pub fn plural<'a>(n: usize, eins: &'a str, mehr: &'a str) -> &'a str {
    if n == 1 { eins } else { mehr }
}

impl Sprache {
    /// An amount as text: "3.492,00 €" in German, "EUR 3,492.00" in English.
    pub fn eur(self, b: Betrag) -> String {
        let mut v = b.abs();
        v.rescale(2);
        let s = v.to_string();
        let (ganz, cent) = s.split_once('.').unwrap_or((&s, "00"));
        let (tausend, komma) = if self == Sprache::De { ('.', ',') } else { (',', '.') };
        let mut g = String::new();
        for (i, c) in ganz.chars().enumerate() {
            if i > 0 && (ganz.len() - i) % 3 == 0 {
                g.push(tausend);
            }
            g.push(c);
        }
        let minus = if b.is_sign_negative() && !b.is_zero() { "-" } else { "" };
        match self {
            Sprache::De => format!("{minus}{g}{komma}{cent} €"),
            Sprache::En => format!("{minus}EUR {g}.{cent}"),
        }
    }
    /// A day as text: "15.09.2026" in German, "15 Sep 2026" in English.
    pub fn tag(self, d: chrono::NaiveDate) -> String {
        match self {
            Sprache::De => d.format("%d.%m.%Y").to_string(),
            Sprache::En => d.format("%-d %b %Y").to_string(),
        }
    }
    /// A month as text: "November 2026" in German, "November 2026" in English.
    pub fn monat(self, d: chrono::NaiveDate) -> String {
        const MONATE: [&str; 12] = [
            "Januar",
            "Februar",
            "März",
            "April",
            "Mai",
            "Juni",
            "Juli",
            "August",
            "September",
            "Oktober",
            "November",
            "Dezember",
        ];
        match self {
            Sprache::De => format!(
                "{} {}",
                MONATE[chrono::Datelike::month0(&d) as usize],
                chrono::Datelike::year(&d)
            ),
            Sprache::En => d.format("%B %Y").to_string(),
        }
    }
    pub fn pick<'a>(self, en: &'a str, de: &'a str) -> &'a str {
        match self {
            Sprache::De => de,
            Sprache::En => en,
        }
    }
    /// The first of `de` and `en` in an `Accept-Language` header, in the order listed.
    pub fn from_accept_language(header: &str) -> Option<Sprache> {
        header
            .split(',')
            .find_map(|tag| Self::from_tag(tag.split(';').next().unwrap_or_default()))
    }
    /// From a language tag or a locale such as `de_DE.UTF-8` (the environment's `LANG`).
    pub fn from_tag(tag: &str) -> Option<Sprache> {
        match tag.trim().get(..2).map(str::to_ascii_lowercase).as_deref() {
            Some("de") => Some(Sprache::De),
            Some("en") => Some(Sprache::En),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Sprache::De => "de",
            Sprache::En => "en",
        }
    }
}

/// A refusal. `message` and `next_step` are English; a refusal a person meets carries the German
/// text too. A German caller gets English where no German text is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: Code,
    /// What is wrong, for a person and an agent.
    pub message: String,
    pub message_de: Option<String>,
    /// What to do next. When a refusal gives none, the default of its code applies
    /// ([`Code::next_step`]).
    pub next_step: Option<String>,
    pub next_step_de: Option<String>,
    /// Fields that complete the refused call when the refusal carries a proposal: merged into its
    /// payload, the same call goes through (`retry_payload` of a problem).
    pub retry_payload: Option<Box<serde_json::Value>>,
}

impl Error {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            message_de: None,
            next_step: None,
            next_step_de: None,
            retry_payload: None,
        }
    }
    /// The fields that complete the refused call ([`Error::retry_payload`]).
    pub fn retry(mut self, payload: serde_json::Value) -> Self {
        self.retry_payload = Some(Box::new(payload));
        self
    }
    /// The retry fields under `key`, for a Command whose payload holds the refused part there.
    pub fn nest(mut self, key: &str) -> Self {
        self.retry_payload = self.retry_payload.map(|v| Box::new(serde_json::json!({ key: *v })));
        self
    }
    /// Without retry fields: the caller's payload does not have the refused part's shape.
    pub fn without_retry(mut self) -> Self {
        self.retry_payload = None;
        self
    }
    /// The German text of the message.
    pub fn de(mut self, message: impl Into<String>) -> Self {
        self.message_de = Some(message.into());
        self
    }
    pub fn next(mut self, step: impl Into<String>) -> Self {
        self.next_step = Some(step.into());
        self
    }
    /// The German text of the next step.
    pub fn next_de(mut self, step: impl Into<String>) -> Self {
        self.next_step_de = Some(step.into());
        self
    }
    /// What is wrong, in the caller's language.
    pub fn detail(&self, sprache: Sprache) -> &str {
        match (sprache, &self.message_de) {
            (Sprache::De, Some(de)) => de,
            _ => &self.message,
        }
    }
    /// The given next step in the caller's language, or the default of the code.
    pub fn next_step(&self, sprache: Sprache) -> &str {
        let given = match sprache {
            Sprache::De => self.next_step_de.as_ref().or(self.next_step.as_ref()),
            Sprache::En => self.next_step.as_ref(),
        };
        given.map_or_else(|| self.code.next_step(sprache), String::as_str)
    }
    /// The Command the English next step names, for an agent whatever the language of the text
    /// (`next_command` of a problem): the first word of it that is the name of a registered Command.
    pub fn next_command(&self) -> Option<&'static str> {
        named_command(self.next_step.as_deref()?)
    }
}

/// The first word of an English text that is the name of a registered Command.
pub fn named_command(text: &str) -> Option<&'static str> {
    let namen = BEFEHLE.lock().unwrap_or_else(|e| e.into_inner());
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
        .find_map(|w| namen.get(w.trim_matches('.')).copied())
}

/// The refusals the domain crates share: an internal error (its text stays technical), a
/// validation refusal and a conflict, each in English and German.
pub fn internal(e: impl std::fmt::Display) -> Error {
    Error::new(Code::Internal, e.to_string())
}

pub fn validation(en: impl Into<String>, de: impl Into<String>) -> Error {
    Error::new(Code::Validation, en).de(de)
}

/// A conflict with its next step.
pub fn conflict(
    en: impl Into<String>,
    de: impl Into<String>,
    next: impl Into<String>,
    next_de: impl Into<String>,
) -> Error {
    Error::new(Code::Conflict, en).de(de).next(next).next_de(next_de)
}

/// A conflict whose next step is the default of the code.
pub fn konflikt(en: impl Into<String>, de: impl Into<String>) -> Error {
    Error::new(Code::Conflict, en).de(de)
}

/// Words a person in the web app never reads: they are for API, CLI and MCP callers.
pub const TECHNISCH: &[&str] = &[
    "header",
    "openapi",
    "--help",
    "bearer",
    "decuma_",
    "decuma login",
    "payload",
    "schema",
    "json",
    "idempotency",
    "/v1/",
    // the field names of a payload, as a serde refusal quotes them
    "`",
];

/// Whether a text is meant for a program or a developer, not for a person ([`TECHNISCH`]).
pub fn technisch(text: &str) -> bool {
    let t = text.to_lowercase();
    TECHNISCH.iter().any(|w| t.contains(w))
}

impl Error {
    /// The refusal of a program with the reason no program runs `entry`, if it has one
    /// (`Command::PERSON_ONLY_REASON`).
    pub fn with_reason(mut self, entry: &Entry) -> Self {
        if let Some((en, de)) = entry.person_only_reason {
            self.message = format!("{}: {en}", self.message.trim_end_matches('.'));
            self.message_de = self.message_de.map(|d| format!("{}: {de}", d.trim_end_matches('.')));
        }
        self
    }
    /// `detail` and `next_step` for the audience: API, CLI and MCP keep the precise technical
    /// texts; a person in the web app (`web`) gets plain words where a text is technical, and the
    /// precise text of an internal error never.
    ///
    /// The one way an error leaves the server (REST problem, MCP tool error): the text of an
    /// internal error (a database message naming relations and constraints, a stack of causes)
    /// reaches no caller; it goes to the server log here.
    pub fn texte(&self, sprache: Sprache, web: bool) -> (&str, &str) {
        if self.code == Code::Internal {
            tracing::error!(error = %self.message, "internal error");
            let (d, n) = self.code.fuer_menschen(sprache);
            // A program's caller is told to report it to the operator, who has the log.
            return (d, if web { n } else { self.code.next_step(sprache) });
        }
        let (detail, next) = (self.detail(sprache), self.next_step(sprache));
        if !web {
            return (detail, next);
        }
        let (d, n) = self.code.fuer_menschen(sprache);
        (
            if technisch(detail) { d } else { detail },
            if technisch(next) { n } else { next },
        )
    }
}

/// The names of every Command and query the registries of this process hold: what
/// [`Error::next_command`] recognises. Every registry adds its names (one test binary builds
/// several registries; the first alone made the result depend on the test order).
static BEFEHLE: std::sync::Mutex<std::collections::BTreeSet<&'static str>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for Error {}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        // A unique constraint is a conflict; say which kind of value, never whose it is.
        if let sqlx::Error::Database(d) = &e
            && d.code().as_deref() == Some("23505")
        {
            return Error::new(Code::Conflict, "a value that must be unique is already in use")
                .de("Ein Wert, der eindeutig sein muss, wird schon verwendet.");
        }
        // A check constraint: the database's text names relations and constraints, so it stays
        // in the server log and the caller gets a neutral refusal with a next step.
        if let sqlx::Error::Database(d) = &e
            && d.code().as_deref() == Some("23514")
        {
            tracing::warn!(error = %e, "check constraint");
            return Error::new(Code::Validation, "this entry does not fit the stored data")
                .de("Diese Angabe passt nicht zu den gespeicherten Daten.")
                .next("Check the values and try again; if it persists, contact support.")
                .next_de("Prüfe deine Angaben und versuche es noch einmal; wenn es bleibt, melde dich beim Support.");
        }
        Error::new(Code::Internal, e.to_string())
    }
}

/// The Account queries an API-Schlüssel may run, for the person who created it: the Kanzlei view,
/// which then answers for the key's own Mandant only (I-01). Every other Account
/// Command or query needs a session.
pub const KONTO_MIT_SCHLUESSEL: &[&str] = &["advisor_firm.list"];

/// A Command or query. Implement it on a unit struct and register it with [`entry`].
pub trait Command: Send + Sync + 'static {
    /// Stable name, `bereich.verb` (for example `buchung.correct`).
    const NAME: &'static str;
    const DESCRIPTION: &'static str;
    const KIND: Kind = Kind::Command;
    const SCOPE: Scope = Scope::Mandant;
    /// Every Command a program can run has one (ADR 0052); none only for exports (`READ_ONLY`)
    /// and the Commands of persons or the installation. Queries have none.
    const FREIGABEKLASSE: Option<Freigabeklasse> = None;
    /// Only a human who is the Inhaber may execute it, whatever the Freigaberichtlinie says.
    const HUMAN_INHABER_ONLY: bool = false;
    /// The feature flag that must be on for the Command to exist.
    const FLAG: Option<&'static str> = None;
    /// Top-level payload and result fields replaced by a placeholder before logging or hashing.
    const SECRET: &'static [&'static str] = &[];
    /// Callable without credentials (registration, sign-in, the installation's flags).
    const PUBLIC: bool = false;
    /// An administration Command for persons (no Freigabeklasse) that a team member may run too;
    /// otherwise administration is the Inhaber's. Not offered to programs (MCP tool list).
    const FUER_TEAM: bool = false;
    /// A critical Command (ADR 0036): a person's session needs the second factor on and a code
    /// confirmed within `STEP_UP_VALIDITY`, else `second_factor_required` (the app sets the factor
    /// up or asks for a code at this moment and retries). No program runs it (MCP, policy).
    const ZWEITER_FAKTOR: bool = false;
    /// The step-up of `ZWEITER_FAKTOR` for a person's session (Bankzugang, rights, Einreichung),
    /// without keeping programs away: an API-Schlüssel keeps its own rules.
    const STEP_UP: bool = false;
    /// Takes the turn of the calling person's Account before that of the Mandant: it ends with both, in
    /// the order of a Command of the Account that reaches into its Mandanten.
    const ACCOUNT_FIRST: bool = false;
    /// The Inhaber's alone, also for a team member with Verwalten: deleting the Mandant,
    /// transferring it, managing the team.
    const NUR_INHABER: bool = false;
    /// The screen where a person confirms when the Freigaberichtlinie asks (`needs_human`);
    /// `{field}` is replaced by that payload field.
    const FREIGABE_ORT: Option<&'static str> = None;
    /// A System Command that records a pending confirmation when the Freigaberichtlinie asks for
    /// this one (`needs_human`): it gets `{ "actor", "payload" }` and returns `bestaetigung_id`.
    const BEI_NACHFRAGE: Option<&'static str> = None;
    /// A stop action: it only ends or pauses something that runs (a Regel, a Serie, a Mahnfall,
    /// a Zugriff, an employment) and never starts, resumes or creates anything. Also one that only
    /// finishes or discards something already in flight whose only way to a consistent state is
    /// finishing it (an open Berichtigung of a locked year, a begun Übermittlung waiting for its
    /// Transferticket, a released or filed Einreichung). An installation that limits functions
    /// keeps these open, so a function can always be halted and nothing is left half done.
    const ANHALTEN: bool = false;
    /// Only hands out existing data as a download (an export): reading, so a credential that only
    /// reads (an API-Schlüssel without Freigabeklassen, ADR 0047) may run it. No Freigabeklasse.
    const READ_ONLY: bool = false;
    /// Who executes it whatever the policy says ([`RunBy`]); anything but `Anyone` is no tool of
    /// a program (MCP `tools/list`, `access.commands`, `access.tools`).
    const RUN_BY: RunBy = RunBy::Anyone;
    /// A list query (payload `Listenabfrage`): its columns, so a tool schema names what `filter`,
    /// `sorting` and `text` take.
    const COLUMNS: Option<&'static liste::Spalten> = None;
    /// Can book a capture or Belege: its handler can reach the booking of a capture, a Buchung by
    /// hand with Belege, a recurring expense's rate (its contract is the Beleg), the booking that
    /// waited for an exchange rate, or an open case's Buchung, also through a Command it runs as
    /// another Actor; or it makes a document the evidence of what is booked later. A policy that checks what a
    /// Command books (the invoice check of its case) knows by this mark which Commands to read; a
    /// path from an unmarked Command fails the tests ([`Ctx::check_books_belege`]).
    const BOOKS_BELEGE: bool = false;
    /// For a Command no program runs (human-only, `FUER_TEAM`, `RunBy::Person`): why, in English
    /// and German. A program's refusal names it, so that it can tell its user instead of retrying.
    const PERSON_ONLY_REASON: Option<(&'static str, &'static str)> = None;
    /// A Freigabe a standing approval of the Mandant gives in place of the person's
    /// ([`Policy::standing_approval`]): the Voranmeldung's.
    const STANDING_APPROVAL: bool = false;
    /// What a decision for the person this Command takes counts against the amount limit.
    const DECISION_AMOUNT: DecisionAmount = DecisionAmount::Sum;

    type Payload: DeserializeOwned + schemars::JsonSchema;
    type Output: Serialize + schemars::JsonSchema;

    fn handle(payload: Self::Payload, ctx: &mut Ctx) -> impl Future<Output = Result<Self::Output, Error>> + Send;

    /// An item of `command.batch` (ADR 0056); none unless the Command states its check.
    const BATCH: bool = false;

    /// Whether this call may run inside a batch, after the policy and before the handler; the group
    /// all items of one batch share (their kind, answer and facts) and what the caller has to have
    /// seen of the item ([`batch::Checked`]). Reads only. A refusal
    /// ([`batch::excluded`]) names what is decided on its own.
    fn batch_check(
        _payload: Self::Payload,
        _ctx: &mut Ctx,
    ) -> impl Future<Output = Result<batch::Checked, Error>> + Send {
        async { Err(batch::excluded(Self::NAME, Self::NAME)) }
    }

    /// The stored first result as a repeated idempotency key answers it: an output that depends on
    /// the rights of the caller is cut to those of now.
    fn replayed(out: Value, _ctx: &mut Ctx) -> impl Future<Output = Result<Value, Error>> + Send {
        async { Ok(out) }
    }

    /// The amount a condition of the Freigaberichtlinie compares ("Buchung up to an amount");
    /// none means a conditional row asks.
    fn betrag(_payload: &Self::Payload) -> Option<Betrag> {
        None
    }
}

type Run = for<'a> fn(Value, &'a mut Ctx) -> BoxFuture<'a, Result<Value, Error>>;

type BatchCheck = for<'a> fn(Value, &'a mut Ctx) -> BoxFuture<'a, Result<batch::Checked, Error>>;

/// A registered Command or query with its metadata, type-erased.
pub struct Entry {
    pub name: &'static str,
    pub description: &'static str,
    pub kind: Kind,
    pub scope: Scope,
    pub freigabeklasse: Option<Freigabeklasse>,
    pub idempotent: bool,
    pub human_inhaber_only: bool,
    pub flag: Option<&'static str>,
    pub secret: &'static [&'static str],
    pub public: bool,
    pub fuer_team: bool,
    pub zweiter_faktor: bool,
    pub step_up: bool,
    pub account_first: bool,
    pub nur_inhaber: bool,
    /// The amount of a payload (`Command::betrag`); none when it does not parse or has none.
    pub betrag: fn(&Value) -> Option<Betrag>,
    pub freigabe_ort: Option<&'static str>,
    pub bei_nachfrage: Option<&'static str>,
    /// `Command::ANHALTEN`.
    pub anhalten: bool,
    /// `Command::READ_ONLY`.
    pub read_only: bool,
    /// `Command::RUN_BY`.
    pub run_by: RunBy,
    /// `Command::COLUMNS`.
    pub columns: Option<&'static liste::Spalten>,
    /// `Command::BOOKS_BELEGE`.
    pub books_belege: bool,
    /// `Command::PERSON_ONLY_REASON`.
    pub person_only_reason: Option<(&'static str, &'static str)>,
    /// `Command::STANDING_APPROVAL`.
    pub standing_approval: bool,
    /// `Command::DECISION_AMOUNT`.
    pub decision_amount: DecisionAmount,
    /// `Command::batch_check` of a Command marked `BATCH`.
    pub batch: Option<BatchCheck>,
    pub payload_schema: fn(&mut schemars::SchemaGenerator) -> schemars::Schema,
    pub output_schema: fn(&mut schemars::SchemaGenerator) -> schemars::Schema,
    validate: fn(&Value) -> Result<(), Error>,
    run: Run,
    replayed: Run,
}

impl Entry {
    /// Reads `payload` as this entry's payload, without running it (guards and dry runs).
    pub fn validate_payload(&self, payload: &Value) -> Result<(), Error> {
        (self.validate)(payload)
    }
}

/// serde repeats the value it refuses, a whole payload or file sent as text included: its beginning
/// is enough to find it.
fn without_echo(text: String) -> String {
    const KEPT: usize = 80;
    // serde's own words end the message; the value before them closes with its quote.
    let Some(end) = [", expected ", ", there are no fields"]
        .iter()
        .filter_map(|t| text.rfind(t))
        .max()
    else {
        return text;
    };
    let end = end - usize::from(text[..end].ends_with(['`', '"']));
    if text[..end].chars().count() <= KEPT {
        return text;
    }
    let head: String = text.chars().take(KEPT).collect();
    format!("{head}…{}", &text[end..])
}

/// The refusal for a payload serde cannot read, with a German sentence generated from the shape of the
/// message (never one per message); used by every surface for every payload.
pub fn aus_serde(e: serde_json::Error) -> Error {
    let text = without_echo(e.to_string());
    // serde names the allowed values of an enum: "unknown variant `x`, expected one of `a`, `b`".
    if let Some((_, werte)) = text.rsplit_once("expected one of ") {
        let werte = werte.split(" at line ").next().unwrap_or(werte);
        return Error::new(Code::Validation, text.clone())
            .de(format!("Dieser Wert ist nicht erlaubt; erlaubt sind {werte}."))
            .next(format!("Use one of {werte}."))
            .next_de(format!("Nimm einen dieser Werte: {werte}."));
    }
    // The German caller gets a German sentence for the common shapes of serde's message.
    let feld = |marker: &str| {
        text.split_once(marker)
            .and_then(|(_, r)| r.split_once('`'))
            .map(|(f, _)| f.to_string())
    };
    let de = if let Some(f) = feld("missing field `") {
        format!("Die Angabe „{f}“ fehlt.")
    } else if let Some(f) = feld("unknown field `") {
        format!("Die Angabe „{f}“ gibt es hier nicht.")
    } else if ["{", "["]
        .iter()
        .any(|c| text.starts_with(&format!("invalid type: string \"{c}")))
    {
        // A client that sent the object as text (seen with programs): the way out is one sentence.
        return Error::new(Code::Validation, text)
            .de("Hier steht ein Text, der JSON enthält, statt des JSON selbst.")
            .next("Send the JSON itself, not a string that holds it.")
            .next_de("Sende das JSON selbst, nicht einen Text, der es enthält.");
    } else if text.contains("invalid") {
        "Eine Angabe hat nicht die erwartete Form, zum Beispiel ein Betrag, ein Datum oder eine Zahl.".to_string()
    } else {
        "Die Anfrage enthält eine ungültige Angabe.".to_string()
    };
    Error::new(Code::Validation, text)
        .de(de)
        .next("Correct the field named above: the payload of <command> is described by `decuma <command> --help` and by the operation <command> in the OpenAPI document (/v1/openapi.json).")
        .next_de("Korrigiere das oben genannte Feld: erlaubte Werte und Felder von <befehl> stehen in `decuma <befehl> --help` und im OpenAPI-Dokument (/v1/openapi.json).")
}

/// Names the Command in the next step of a payload refusal, where [`aus_serde`] can only say
/// `<command>`.
fn fuer_befehl(mut e: Error, name: &str) -> Error {
    for n in [&mut e.next_step, &mut e.next_step_de].into_iter().flatten() {
        *n = n.replace("<command>", name).replace("<befehl>", name);
    }
    e
}

/// A payload or output schema with every subschema inlined (JSON Schema 2020-12), as the CLI,
/// the MCP tools and the tool catalogue show it.
pub fn inline_schema(f: fn(&mut schemars::SchemaGenerator) -> schemars::Schema) -> Value {
    let mut g = schemars::generate::SchemaSettings::draft2020_12()
        .with(|s| s.inline_subschemas = true)
        .into_generator();
    f(&mut g).to_value()
}

/// Refuses an integer beyond ±(2^53 - 1) anywhere in a payload, naming its field: the canonical JSON
/// of the log and of an idempotency key (RFC 8785) cannot carry it. Part of the validation every way
/// into a handler runs (execute, the dry runs, a query, `Ctx::ausfuehren`).
fn safe_integers(v: &Value, path: &str) -> Result<(), Error> {
    const MAX: u64 = (1 << 53) - 1;
    match v {
        Value::Number(n)
            if n.as_i64()
                .map(i64::unsigned_abs)
                .or(n.as_u64())
                .is_some_and(|x| x > MAX) =>
        {
            Err(Error::new(
                Code::Validation,
                format!("{path}: {n} is beyond the integers a payload can carry (at most {MAX})"),
            )
            .de(format!(
                "{path}: {n} ist zu groß; eine ganze Zahl darf höchstens {MAX} sein."
            ))
            .next(format!(
                "Send {path} as text if it is an identifier, or a smaller number."
            ))
            .next_de(format!(
                "Sende {path} als Text, wenn es eine Kennung ist, sonst eine kleinere Zahl."
            )))
        }
        Value::Array(a) => a
            .iter()
            .enumerate()
            .try_for_each(|(i, x)| safe_integers(x, &format!("{path}[{i}]"))),
        Value::Object(m) => m.iter().try_for_each(|(k, x)| {
            let path = if path.is_empty() {
                k.clone()
            } else {
                format!("{path}.{k}")
            };
            safe_integers(x, &path)
        }),
        _ => Ok(()),
    }
}

pub fn entry<C: Command>() -> Entry {
    fn validate<C: Command>(v: &Value) -> Result<(), Error> {
        safe_integers(v, "")?;
        C::Payload::deserialize(v)
            .map(|_| ())
            .map_err(|e| fuer_befehl(aus_serde(e), C::NAME))
    }
    fn betrag<C: Command>(v: &Value) -> Option<Betrag> {
        C::Payload::deserialize(v).ok().as_ref().and_then(C::betrag)
    }
    fn run<C: Command>(v: Value, ctx: &mut Ctx) -> BoxFuture<'_, Result<Value, Error>> {
        Box::pin(async move {
            let payload: C::Payload = serde_json::from_value(v).map_err(|e| fuer_befehl(aus_serde(e), C::NAME))?;
            let out = C::handle(payload, ctx).await?;
            serde_json::to_value(out).map_err(|e| Error::new(Code::Internal, e.to_string()))
        })
    }
    fn replayed<C: Command>(v: Value, ctx: &mut Ctx) -> BoxFuture<'_, Result<Value, Error>> {
        Box::pin(C::replayed(v, ctx))
    }
    fn batch_check<C: Command>(v: Value, ctx: &mut Ctx) -> BoxFuture<'_, Result<batch::Checked, Error>> {
        Box::pin(async move {
            let payload: C::Payload = serde_json::from_value(v).map_err(|e| fuer_befehl(aus_serde(e), C::NAME))?;
            C::batch_check(payload, ctx).await
        })
    }
    Entry {
        name: C::NAME,
        description: C::DESCRIPTION,
        kind: C::KIND,
        scope: C::SCOPE,
        freigabeklasse: C::FREIGABEKLASSE,
        // Every Command a caller signs in for takes an idempotency key (od-ext item 4).
        idempotent: C::KIND == Kind::Command && C::SCOPE != Scope::Installation,
        human_inhaber_only: C::HUMAN_INHABER_ONLY,
        flag: C::FLAG,
        secret: C::SECRET,
        public: C::PUBLIC,
        fuer_team: C::FUER_TEAM,
        zweiter_faktor: C::ZWEITER_FAKTOR,
        step_up: C::STEP_UP,
        account_first: C::ACCOUNT_FIRST,
        nur_inhaber: C::NUR_INHABER,
        betrag: betrag::<C>,
        freigabe_ort: C::FREIGABE_ORT,
        bei_nachfrage: C::BEI_NACHFRAGE,
        anhalten: C::ANHALTEN,
        read_only: C::READ_ONLY,
        run_by: C::RUN_BY,
        columns: C::COLUMNS,
        books_belege: C::BOOKS_BELEGE,
        person_only_reason: C::PERSON_ONLY_REASON,
        standing_approval: C::STANDING_APPROVAL,
        decision_amount: C::DECISION_AMOUNT,
        batch: if C::BATCH { Some(batch_check::<C>) } else { None },
        payload_schema: |g| g.subschema_for::<C::Payload>(),
        output_schema: |g| g.subschema_for::<C::Output>(),
        validate: validate::<C>,
        run: run::<C>,
        replayed: replayed::<C>,
    }
}

/// A feature flag: a capability that depends on an outside grant. Declared in code by the crate
/// that owns the capability; switched on by the configuration of the installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Flag {
    pub name: &'static str,
    pub description: &'static str,
}

/// All Commands and queries of a build, assembled at compile time from the lists of its crates,
/// without the ones behind a flag that is off.
pub struct Registry {
    entries: BTreeMap<&'static str, Entry>,
    flags: Vec<(Flag, bool)>,
}

impl Registry {
    /// Panics on a duplicate name, an installation-scoped Command or an undeclared flag:
    /// such a build must not start.
    pub fn new(entries: impl IntoIterator<Item = Entry>, declared: &[Flag], on: &[&str]) -> Self {
        let mut map = BTreeMap::new();
        for e in entries {
            assert!(
                !(e.scope == Scope::Installation && e.kind == Kind::Command),
                "Command {} in installation scope",
                e.name
            );
            assert!(
                e.flag.is_none_or(|f| declared.iter().any(|d| d.name == f)),
                "Command {} names an undeclared flag",
                e.name
            );
            if e.flag.is_some_and(|f| !on.contains(&f)) {
                continue;
            }
            assert!(map.insert(e.name, e).is_none(), "Command registered twice");
        }
        let flags = declared.iter().map(|f| (*f, on.contains(&f.name))).collect();
        BEFEHLE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(map.keys().copied());
        Self { entries: map, flags }
    }
    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.entries.get(name)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values()
    }
    /// The declared flags with their state in this installation.
    pub fn flags(&self) -> &[(Flag, bool)] {
        &self.flags
    }
}

/// Reads the flags that are on from a comma-separated list (environment `DECUMA_FLAGS`);
/// an unknown name is an error that stops the start.
pub fn parse_flags(list: &str, declared: &[Flag]) -> Result<Vec<&'static str>, String> {
    list.split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(|n| {
            declared.iter().find(|f| f.name == n).map(|f| f.name).ok_or_else(|| {
                let known: Vec<_> = declared.iter().map(|f| f.name).collect();
                format!(
                    "unknown feature flag {n:?} in DECUMA_FLAGS; known flags: {}",
                    known.join(", ")
                )
            })
        })
        .collect()
}

/// The Commands and queries of this crate: verification of a chain, the dead-letter list.
pub fn commands() -> Vec<Entry> {
    vec![
        entry::<chain::HistoryCheck>(),
        entry::<chain::AccountHistoryCheck>(),
        entry::<outbox::UnzustellbareEvents>(),
        entry::<surface::Flags>(),
        entry::<surface::AccessFlags>(),
        entry::<surface::Befehle>(),
        entry::<surface::Werkzeuge>(),
        entry::<surface::CommandCheck>(),
        entry::<batch::CommandBatch>(),
    ]
}

/// Shared services of the installation that handlers need (object storage, configuration),
/// looked up by type.
#[derive(Clone, Default)]
pub struct Services(std::collections::HashMap<std::any::TypeId, Arc<dyn std::any::Any + Send + Sync>>);

/// Entries of the registry that exist only for the callers a hook of the installation admits, a
/// service ([`HiddenEntries`]). To anyone else, signed out included, REST and MCP answer a hidden
/// name exactly as a name that does not exist (before reading the body or the arguments), and
/// neither the OpenAPI document, `access.commands` (the MCP tool list) nor the hints of an unknown
/// name ("did you mean", the other kind's path) name one.
/// The handlers still check their own rights; this only keeps the entries out of sight.
pub trait Hidden: Send + Sync {
    /// Whether `name` is a hidden entry.
    fn hides(&self, name: &str) -> bool;
    /// Whether this Actor sees the hidden entries.
    fn admits<'a>(&'a self, pool: &'a PgPool, actor: &'a Actor) -> BoxFuture<'a, bool>;
}

/// Whether the installation's hook ([`HiddenEntries`]) hides `name` from `actor`.
async fn hidden_from(services: &Services, pool: &PgPool, actor: &Actor, name: &str) -> bool {
    match services.get::<HiddenEntries>() {
        Ok(h) if h.0.hides(name) => !h.0.admits(pool, actor).await,
        _ => false,
    }
}

/// The installation's [`Hidden`] hook, registered in its [`Services`].
#[derive(Clone)]
pub struct HiddenEntries(pub Arc<dyn Hidden>);

/// How the installation's services look in a dry run ([`Executor::dry_run`]): the server registers
/// one that keeps only the services it knows to be safe and swaps mail and transmission for a form
/// that sends nothing; every other service is absent. An installation with services of its own
/// registers its own function too. Without it, a dry run is refused.
#[derive(Clone, Copy)]
pub struct DryRunServices(pub fn(&Services) -> Services);

impl Services {
    /// Without the service of type `T` (a dry run takes a port away).
    pub fn without<T: 'static>(mut self) -> Self {
        self.0.remove(&std::any::TypeId::of::<T>());
        self
    }
    /// With the service of type `T` from `from`, if it has one (a dry run keeps what it knows).
    pub fn copy<T: 'static>(mut self, from: &Services) -> Self {
        let id = std::any::TypeId::of::<T>();
        if let Some(s) = from.0.get(&id) {
            self.0.insert(id, s.clone());
        }
        self
    }
    pub fn with<T: Send + Sync + 'static>(mut self, service: T) -> Self {
        self.0.insert(std::any::TypeId::of::<T>(), Arc::new(service));
        self
    }
    pub fn with_arc<T: Send + Sync + 'static>(mut self, service: Arc<T>) -> Self {
        self.0.insert(std::any::TypeId::of::<T>(), service);
        self
    }
    pub fn get<T: Send + Sync + 'static>(&self) -> Result<Arc<T>, Error> {
        self.0
            .get(&std::any::TypeId::of::<T>())
            .and_then(|s| s.clone().downcast::<T>().ok())
            .ok_or_else(|| {
                Error::new(
                    Code::Internal,
                    format!("service {} not configured", std::any::type_name::<T>()),
                )
            })
    }
}

/// What a handler works with: the open transaction (row-level security set to the target),
/// the Actor, the target, the instance time, and the Events it emits.
pub struct Ctx {
    pub tx: Transaction<'static, Postgres>,
    pub registry: Arc<Registry>,
    pub policy: Arc<dyn Policy>,
    pub services: Arc<Services>,
    /// For writes that must outlive a failing Command (a failed sign-in is counted).
    pub pool: PgPool,
    pub actor: Actor,
    pub target: Target,
    pub now: DateTime<Utc>,
    /// For a moment later than `now`, in a handler that waits for something outside.
    pub clock: Arc<dyn Clock>,
    /// The session the call came with, if any.
    pub session: Option<Uuid>,
    /// The caller's network address, if known.
    pub address: Option<String>,
    /// The caller's language: of warnings, texts in results and outgoing mail.
    pub sprache: Sprache,
    /// False when the chain the entry would go to is deleted by the Command itself.
    pub log: bool,
    /// The idempotency key of the call, if any (an Einlieferung records it).
    pub idempotency_key: Option<String>,
    /// The origin the caller set ([`Origin`]); logged with every entry of this call.
    pub origin: Option<Origin>,
    /// True in a dry run ([`Executor::dry_run`]): the transaction is rolled back, so a handler that
    /// writes outside it (object storage, a transaction of its own) skips that write.
    pub dry_run: bool,
    /// The batch this Command is an item of; logged with every entry of the call.
    batch: Option<Uuid>,
    /// True while a Command runs inside another one ([`Ctx::ausfuehren`]: a confirmation, a Regel) or
    /// as an item of a batch: what leaves the installation for good runs only as a call of its own.
    pub nested: bool,
    /// The running Command's [`Command::BOOKS_BELEGE`].
    books_belege: bool,
    events: Vec<(String, Value)>,
    warnungen: Vec<Warnung>,
    begruendung: Option<String>,
    asks: Option<Arc<ask::Asks>>,
    /// The API-Schlüssel's grant to decide for the person, read before the handler.
    delegate: Option<Delegate>,
    /// Set when the handler took a decision through `delegate` (or asked, for `RunBy::Decision`).
    delegated: std::sync::atomic::AtomicBool,
    asked: std::sync::atomic::AtomicBool,
    /// A delegated decision was kept with the person: its item lies above the amount limit.
    major: std::sync::atomic::AtomicBool,
    /// What the delegated decision concerns, for its audit and the amount limit.
    decision_item: Option<DecisionItem>,
    /// Values computed once per query: its transaction is read only, so they cannot change while it
    /// runs, and a query reading the same state through several sub-queries computes it once
    /// (#226). None for a Command, whose own writes would make a value stale.
    memo: Option<std::collections::HashMap<String, Arc<dyn std::any::Any + Send + Sync>>>,
}

/// A warning in the result of a successful Command or query: it never blocks (a refusal does).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Warnung {
    /// Stable code, named in the ticket that introduces the warning.
    pub code: String,
    pub text: String,
    /// The Command or query the text names, whatever its language; absent when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_command: Option<String>,
}

/// Whether an unmarked Command's booking is refused ([`Ctx::check_books_belege`]): always in a debug
/// build, in a release build unless a person runs it.
fn refuses_unmarked(marked: bool, person: bool, debug: bool) -> bool {
    !marked && (debug || !person)
}

impl Ctx {
    pub fn db(&mut self) -> &mut PgConnection {
        &mut self.tx
    }
    /// Called where a capture or Belege are booked: the Command running is marked
    /// [`Command::BOOKS_BELEGE`]. A path from an unmarked Command is refused: for every Actor in a
    /// debug build (its tests), in a release build for every Actor but a person, whom no policy on
    /// what a Command books concerns.
    pub fn check_books_belege(&self) -> Result<(), Error> {
        let person = matches!(self.actor, Actor::Human { .. });
        if !refuses_unmarked(self.books_belege, person, cfg!(debug_assertions)) {
            return Ok(());
        }
        tracing::error!("a Command not marked BOOKS_BELEGE reaches the booking of a capture or Belege");
        Err(Error::new(
            Code::NotAllowed,
            "this Command books a Beleg only for a person; a program, a Regel or an Agent does not run it this way",
        )
        .de("Dieser Befehl bucht einen Beleg nur für einen Menschen.")
        .next("Book the Beleg with buchung.record, or ask a person of the Mandant.")
        .next_de("Buche den Beleg über die Erfassung oder bitte einen Menschen des Mandanten."))
    }
    /// A value [`Ctx::memo_put`] stored under `key` for the current target during this query;
    /// always None in a Command. Keyed by target: a query that switches between Mandanten (the
    /// Kanzlei list) never reads another Mandant's value.
    pub fn memo<T: std::any::Any + Send + Sync>(&self, key: &str) -> Option<Arc<T>> {
        let key = format!("{:?} {key}", self.target);
        self.memo.as_ref()?.get(&key)?.clone().downcast().ok()
    }
    /// Whether this call keeps values with [`Ctx::memo_put`] (a query; never a Command).
    pub fn memoizes(&self) -> bool {
        self.memo.is_some()
    }
    /// Keeps `v` for the rest of this query, for the current target (a no-op in a Command).
    pub fn memo_put<T: std::any::Any + Send + Sync>(&mut self, key: String, v: T) {
        let key = format!("{:?} {key}", self.target);
        if let Some(m) = self.memo.as_mut() {
            m.insert(key, Arc::new(v));
        }
    }
    /// Checks this call as an item of the batch, and its log entries name it.
    async fn in_batch(&mut self, entry: &Entry, payload: &Value, b: &batch::Batch) -> Result<(), Error> {
        let check = entry.batch.ok_or_else(|| batch::excluded(entry.name, entry.name))?;
        let checked = check(payload.clone(), self).await?;
        b.check(checked, matches!(self.actor, Actor::Human { .. }))?;
        self.batch = Some(b.id);
        Ok(())
    }

    /// The batch check of a Command this one runs inside itself (`confirmation.accept`).
    pub async fn batch_check_of(&mut self, name: &str, payload: Value) -> Result<batch::Checked, Error> {
        let check = self.registry.get(name).and_then(|e| e.batch);
        match check {
            Some(check) => check(payload, self).await,
            None => Err(batch::excluded(name, name)),
        }
    }

    /// Whether a Command is the person's alone, never delegated: run by a person only, or marked
    /// human Inhaber only without a delegate's way through (a decision, a standing approval).
    pub fn personal(&self, name: &str) -> bool {
        self.registry.get(name).is_some_and(|e| {
            e.run_by == RunBy::Person || (e.human_inhaber_only && e.run_by != RunBy::Decision && !e.standing_approval)
        })
    }
    /// The Begründung the caller gave, if any (it is written to the Command-Log).
    pub fn begruendung(&self) -> Option<&str> {
        self.begruendung.as_deref()
    }
    /// Whether a decision on the facts of the books stands as the person's: a person of the Mandant,
    /// or an API-Schlüssel the Inhaber granted the class `decision` (its use is audited after the
    /// handler: basis, evidence, amount limit). Every check that keeps such a decision with a
    /// person asks this, never the Actor's kind.
    pub fn decides_as_person(&self) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        self.asked.store(true, Relaxed);
        match &self.actor {
            Actor::Human { .. } => true,
            Actor::ApiSchluessel { id } => match &self.delegate {
                Some(d) if d.key_id == *id => {
                    // Above the Mandant's limit the decision is a major one: the person's (D-414 (8)).
                    if self.over_limit().is_some() {
                        self.major.store(true, Relaxed);
                        return false;
                    }
                    self.delegated.store(true, Relaxed);
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }
    /// The check of a `RunBy::Decision` Command: refused `needs_human` unless the decision stands
    /// as the person's ([`Ctx::decides_as_person`]).
    pub fn require_person_decision(&self, command: &str) -> Result<(), Error> {
        if self.decides_as_person() {
            return Ok(());
        }
        Err(Error::new(
            Code::NeedsHuman,
            format!("{command} is a decision of the person: a person of the Mandant, or an API-Schlüssel the Inhaber let decide for her"),
        )
        .de("Das entscheidet die Person selbst oder ein API-Schlüssel, den der Inhaber für sie entscheiden lässt.")
        .next("Ask the person to decide it, or the Inhaber to grant your API-Schlüssel the class decision.")
        .next_de("Bitte die Person, das zu entscheiden, oder den Inhaber, deinem API-Schlüssel die Klasse „Für die Person entscheiden“ zu geben."))
    }
    /// Why the item of this decision is a major one, if it is: its Command is on the Mandant's list
    /// of major decisions, or its sum is above the limit or not known in euro (fail closed). The part
    /// of an item a call names (the rows of a Buchung) counts with what earlier delegated calls
    /// decided on the same Beleg or case. Read from the Command's one declaration
    /// (`Command::DECISION_AMOUNT`).
    fn over_limit(&self) -> Option<Major> {
        let d = self.delegate.as_ref()?;
        let item = self.decision_item.as_ref();
        let (command, kind) = item.map_or(("", DecisionAmount::Sum), |i| (i.command, i.kind));
        let listed = (kind == DecisionAmount::Major && !d.major_removed.iter().any(|c| c == command))
            || d.major_added.iter().any(|c| c == command);
        if listed {
            return Some(Major::Listed);
        }
        if kind != DecisionAmount::Sum {
            return None;
        }
        let limit = d.amount_limit?;
        let counted = item.and_then(|i| {
            i.amount.map(|a| match i.whole {
                true => a.abs(),
                false => a.abs() + i.before,
            })
        });
        match counted {
            Some(a) if a <= limit => None,
            Some(a) => Some(Major::Above(a, limit)),
            None => Some(Major::Unknown(limit)),
        }
    }
    /// The Commands declared major (`DecisionAmount::Major`): the Mandant's list of major decisions
    /// where the Inhaber set none.
    pub fn declared_major(&self) -> Vec<String> {
        self.registry
            .iter()
            .filter(|e| e.decision_amount == DecisionAmount::Major)
            .map(|e| e.name.to_string())
            .collect()
    }
    /// Whether a name is a Command of the registry (not a query).
    pub fn is_command(&self, name: &str) -> bool {
        self.registry.get(name).is_some_and(|e| e.kind == Kind::Command)
    }
    /// Whether the installation's hook ([`HiddenEntries`]) hides `name` from this caller: to them it
    /// does not exist.
    pub async fn hides(&self, name: &str) -> bool {
        hidden_from(&self.services, &self.pool, &self.actor, name).await
    }
    /// What a decision of this handler concerns (a Beleg's or case's line and its whole gross amount
    /// in euro, None when not known): named in the audit of a delegated decision and compared with
    /// the Mandant's amount limit.
    pub fn decision_item(&mut self, line: impl Into<String>, amount: Option<Betrag>) {
        let i = self.decision_item.take().unwrap_or_default();
        self.decision_item = Some(DecisionItem {
            line: line.into(),
            amount,
            whole: true,
            before: Betrag::ZERO,
            ..i
        });
    }
    /// Takes the declaration of another Command for this decision (`Command::DECISION_AMOUNT`):
    /// the same decision reached through another Command (a question's answer) counts alike.
    pub fn decision_as(&mut self, command: &str) {
        let e = self.registry.get(command).map(|e| (e.name, e.decision_amount));
        if let (Some(i), Some((name, kind))) = (self.decision_item.as_mut(), e) {
            i.command = name;
            i.kind = kind;
            i.line = name.to_string();
        }
    }
    /// Names one more id the decision concerns (a case, a question): the audit carries it, so its
    /// Event is hidden with that row and can be joined to it.
    pub fn decision_target(&mut self, field: &str, id: Uuid) {
        if let Some(i) = self.decision_item.as_mut() {
            i.target.insert(field.into(), Value::String(id.to_string()));
        }
    }
    /// A refusal that keeps a decision with the person because its item lies above the amount limit
    /// names the item, its amount and the limit.
    fn name_limit(&self, e: Error) -> Error {
        if e.code != Code::NeedsHuman || !self.major.load(std::sync::atomic::Ordering::Relaxed) {
            return e;
        }
        let Some(major) = self.over_limit() else {
            return e;
        };
        let line = self.decision_item.as_ref().map_or("", |i| i.line.as_str());
        let (en, de) = (e.detail(Sprache::En).to_string(), e.detail(Sprache::De).to_string());
        let (why, why_de) = match major {
            Major::Listed => (
                format!("{line} is on the Mandant's list of major decisions (delegation.set_major_decisions)"),
                format!("{line} steht auf der Liste der großen Entscheidungen"),
            ),
            Major::Above(a, limit) => (
                format!(
                    "{line} ({}) is above the limit of {}",
                    Sprache::En.eur(a),
                    Sprache::En.eur(limit)
                ),
                format!(
                    "{line} ({}) liegt über der Grenze von {}",
                    Sprache::De.eur(a),
                    Sprache::De.eur(limit)
                ),
            ),
            Major::Unknown(limit) => (
                format!(
                    "the amount of {line} in euro is not known, so it counts as above the limit of {}",
                    Sprache::En.eur(limit)
                ),
                format!(
                    "der Betrag von {line} in Euro ist nicht bekannt und zählt daher als über der Grenze von {}",
                    Sprache::De.eur(limit)
                ),
            ),
        };
        Error {
            message: format!("{en}: a major decision stays the person's: {why}"),
            message_de: Some(format!("{de} Eine große Entscheidung trifft die Person: {why_de}.")),
            ..e
        }
    }
    /// After a handler: a `RunBy::Decision` Command whose handler never asked is refused; a
    /// delegated decision needs its basis (the Begründung) and is recorded (`decision.delegated`).
    fn audit_delegation(&mut self, entry: &Entry) -> Result<(), Error> {
        use std::sync::atomic::Ordering::Relaxed;
        if entry.run_by == RunBy::Decision && !self.asked.load(Relaxed) {
            return Err(Error::new(
                Code::Internal,
                format!("{} decided without asking who decides", entry.name),
            ));
        }
        if !self.delegated.load(Relaxed) {
            return Ok(());
        }
        let d = self.delegate.clone().expect("delegated only with a delegate");
        let item = self.decision_item.clone().unwrap_or_else(|| DecisionItem {
            line: entry.name.to_string(),
            ..Default::default()
        });
        let basis =
            self.begruendung
                .clone()
                .filter(|b| !b.trim().is_empty())
                .ok_or_else(|| {
                    Error::new(
                Code::Validation,
                format!("a decision for the person states its basis ({}): give a rationale", entry.name),
            )
            .de("Eine Entscheidung für die Person nennt ihre Grundlage: gib eine Begründung an.")
            .next("Repeat the call with a rationale: what the decision rests on (the person's words, the documents).")
            .next_de("Wiederhole den Aufruf mit einer Begründung: worauf die Entscheidung beruht.")
                })?;
        let origin = self.origin.clone();
        self.emit(
            "decision.delegated",
            serde_json::json!({
                "command": entry.name,
                "key_id": d.key_id,
                "granted_by": d.granted_by.0,
                "granted_at": d.granted_at,
                "basis": basis,
                "evidence": origin,
                "line": item.line,
                "amount": item.amount,
                // A part of its item (rows of a Buchung): counted with the next call on the same target.
                "partial": !item.whole,
                "target": item.target,
            }),
        );
        Ok(())
    }
    /// The time zone of the installation (the `Zeitzone` service; Europe/Berlin without one).
    pub fn zeitzone(&self) -> zeitzone::Zeitzone {
        self.services
            .get::<zeitzone::Zeitzone>()
            .map(|z| *z)
            .unwrap_or_default()
    }
    /// Today: the calendar day of the instance clock in the time zone of the installation.
    pub fn heute(&self) -> chrono::NaiveDate {
        self.zeitzone().tag(self.now)
    }
    /// Adds a warning to the result (`warnings` on REST, CLI and MCP), in the caller's language.
    pub fn warn(&mut self, code: &str, en: &str, de: &str) {
        // Asked once per result, however often the code path runs (frist.list reads several years).
        let text = self.sprache.pick(en, de);
        if self.warnungen.iter().any(|w| w.code == code && w.text == text) {
            return;
        }
        self.warnungen.push(Warnung {
            code: code.into(),
            text: self.sprache.pick(en, de).into(),
            next_command: named_command(en).map(Into::into),
        });
    }
    /// The codes of the warnings so far in this run.
    pub fn warning_codes(&self) -> Vec<String> {
        self.warnungen.iter().map(|w| w.code.clone()).collect()
    }
    /// Emits an Event, written to the outbox with the log entry.
    pub fn emit(&mut self, event_type: &str, payload: impl Serialize) {
        let v = serde_json::to_value(payload).expect("event payload serialises");
        self.events.push((event_type.to_string(), v));
    }
    /// The number of Events emitted so far in this run: a mark for the two methods below.
    pub fn event_count(&self) -> usize {
        self.events.len()
    }
    /// Drops the Events emitted after the mark `n` (their writes were rolled back to a savepoint).
    pub fn truncate_events(&mut self, n: usize) {
        self.events.truncate(n);
    }
    /// Sets `key` in the payload of every Event of `event_type` emitted after the mark `n`.
    pub fn annotate_events_since(&mut self, n: usize, event_type: &str, key: &str, value: Value) {
        for (t, p) in self.events.iter_mut().skip(n) {
            if t == event_type
                && let Value::Object(m) = p
            {
                m.insert(key.into(), value.clone());
            }
        }
    }
    /// The payloads of the Events of this type emitted so far in this run.
    pub fn emitted<'a>(&'a self, event_type: &'a str) -> impl Iterator<Item = &'a Value> {
        self.events.iter().filter(move |e| e.0 == event_type).map(|e| &e.1)
    }
    /// Switches the transaction to another Mandant or Account: its row-level security setting
    /// and chain lock. The log entry and Events go to the target set last.
    pub async fn set_target(&mut self, target: Target) -> Result<(), Error> {
        let (_, _, setting) = target.sql();
        sqlx::query("select set_config($1, $2, true)")
            .bind(setting)
            .bind(target.id().to_string())
            .execute(&mut *self.tx)
            .await?;
        self.hold(target).await?;
        self.target = target;
        Ok(())
    }
    /// Takes the turn of another Mandant or Account until this Command ends, without switching to it:
    /// before anything a rollback does not undo.
    pub async fn hold(&mut self, target: Target) -> Result<(), Error> {
        let limit = turn::limit(&self.services);
        chain::lock(&mut self.tx, target, limit).await
    }
    /// Runs another registered Command inside this transaction, for the same Actor and target:
    /// the policy (with the capabilities of a team member) is asked, "human Inhaber only" is
    /// refused, and the inner Command gets its own log entry before the outer one. Its Events go
    /// out with the outer Command's.
    /// `begruendung` replaces the outer Begründung for the inner entry (the origin of a confirmed
    /// Command).
    /// A refusal can come after writes of the inner Command: a handler that catches it and goes on
    /// runs this inside a savepoint and rolls back to it.
    pub async fn ausfuehren(&mut self, name: &str, payload: Value, begruendung: Option<&str>) -> Result<Value, Error> {
        let registry = self.registry.clone();
        let entry = registry
            .get(name)
            .filter(|e| e.kind == Kind::Command && e.scope == self.target.scope())
            .ok_or_else(|| {
                Error::new(Code::UnknownCommand, format!("unknown command: {name}"))
                    .de(format!("Diesen Befehl gibt es nicht: {name}"))
            })?;
        (entry.validate)(&payload)?;
        check_run_by(entry, &self.actor)?;
        if entry.human_inhaber_only {
            return Err(Error::new(
                Code::NotAllowed,
                format!("This cannot run inside another Command ({name})"),
            )
            .de("Das kann nicht innerhalb eines anderen Befehls laufen."));
        }
        // A confirmation (confirmation.accept) or a repeated Regel run is the person's call too.
        step_up(&self.pool, entry, &self.actor, self.session, self.now).await?;
        let policy = self.policy.clone();
        let actor = self.actor.clone();
        let origin = self.origin.clone();
        let entscheidung = policy
            .decide(&mut self.tx, &actor, self.target, entry, &payload, origin.as_ref())
            .await?;
        policy.limit(&mut self.tx, &actor, self.target, entry, &payload).await?;
        if entscheidung == Decision::AskHuman {
            return Err(needs_confirmation(entry, &payload));
        }
        let logged = redact(&payload, entry.secret);
        let outer = std::mem::replace(&mut self.books_belege, entry.books_belege);
        let outer_nested = std::mem::replace(&mut self.nested, true);
        let out = (entry.run)(payload, self).await;
        self.nested = outer_nested;
        self.books_belege = outer;
        let out = out?;
        chain::append(
            &mut self.tx,
            self.target,
            &chain::Fields {
                at: self.now,
                actor: &actor,
                command: entry.name,
                payload: &logged,
                result: &redact(&out, entry.secret),
                freigabeklasse: entry.freigabeklasse,
                begruendung: begruendung.or(self.begruendung.as_deref()),
                origin: self.origin.as_ref(),
                batch: self.batch,
            },
            None,
        )
        .await?;
        Ok(out)
    }
    /// Only for a person's own act (owner-only apply).
    /// `ausfuehren` with a Begründung the inner handler also sees (a Command that requires one).
    /// Only for a person's own act (the Umstieg applied by its Inhaber): `ausfuehren` keeps the
    /// outer Begründung for the handler, so a machine origin ("Regel …; bestätigt") never
    /// satisfies such a check.
    pub async fn ausfuehren_begruendet(
        &mut self,
        name: &str,
        payload: Value,
        begruendung: &str,
    ) -> Result<Value, Error> {
        let aussen = self.begruendung.replace(begruendung.to_string());
        let out = self.ausfuehren(name, payload, None).await;
        self.begruendung = aussen;
        out
    }
    /// Whether this Actor could run `name` here without being asked (the checks of `ausfuehren`;
    /// nothing runs).
    pub async fn darf(&mut self, name: &str) -> Result<bool, Error> {
        let registry = self.registry.clone();
        let Some(entry) = registry.get(name) else {
            return Ok(false);
        };
        if entry.human_inhaber_only || check_run_by(entry, &self.actor).is_err() {
            return Ok(false);
        }
        let policy = self.policy.clone();
        let actor = self.actor.clone();
        let origin = self.origin.clone();
        let p = serde_json::json!({});
        let d = policy
            .decide(&mut self.tx, &actor, self.target, entry, &p, origin.as_ref())
            .await;
        Ok(
            matches!(d, Ok(Decision::Allow))
                && policy.limit(&mut self.tx, &actor, self.target, entry, &p).await.is_ok(),
        )
    }
    /// Appends an entry with this Command's Actor, time and Begründung to the chain of another
    /// target (creating a Mandant is entry 1 of its chain). Switches the setting to it.
    pub async fn log_in(
        &mut self,
        target: Target,
        command: &str,
        payload: &Value,
        result: &Value,
    ) -> Result<(), Error> {
        let back = self.target;
        self.set_target(target).await?;
        chain::append(
            &mut self.tx,
            target,
            &chain::Fields {
                at: self.now,
                actor: &self.actor,
                command,
                payload,
                result,
                freigabeklasse: None,
                begruendung: self.begruendung.as_deref(),
                origin: self.origin.as_ref(),
                batch: self.batch,
            },
            None,
        )
        .await?;
        self.set_target(back).await
    }
}

/// Whether an admitted Actor is the human Inhaber of the target, a human team member with a
/// Zugriff (and whether it allows a Freigabe), or someone else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Inhaber,
    Zugriff { freigabe: bool, verwalten: bool },
    Other,
}

impl Access {
    /// The mark "human Inhaber only": a human who is the Inhaber; for the Freigabe of a filing
    /// (Freigabeklasse `filing`) also a human team member with the Freigabe capability. Fixed in
    /// code: an API-Schlüssel, a Regel, an Agent and the installation never pass, whatever the
    /// data say.
    pub fn human_inhaber_only_passes(self, actor: &Actor, entry: &Entry) -> bool {
        matches!(actor, Actor::Human { .. })
            && match self {
                Access::Inhaber => true,
                // The Freigabe needs its own capability; Verwalten passes the other human-only
                // Commands except those marked NUR_INHABER (deleting the Mandant, the team).
                Access::Zugriff { freigabe, verwalten } => {
                    if entry.freigabeklasse == Some(Freigabeklasse::Filing) {
                        freigabe
                    } else {
                        verwalten && !entry.nur_inhaber
                    }
                }
                Access::Other => false,
            }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    AskHuman,
}

/// An API-Schlüssel that decides for the person ([`Policy::delegate`]): who granted it the class
/// `decision` and when, and the amount above which a decision stays the person's (none: no limit).
/// Why a decision for the person stays the person's: see [`Ctx::over_limit`].
enum Major {
    Listed,
    Above(Betrag, Betrag),
    Unknown(Betrag),
}

/// What a decision for the person concerns: see [`Ctx::decision_item`].
#[derive(Clone, Debug)]
struct DecisionItem {
    command: &'static str,
    kind: DecisionAmount,
    line: String,
    amount: Option<Betrag>,
    /// The whole item (a Beleg's gross), not the part one call names.
    whole: bool,
    /// What earlier delegated calls decided on parts of the same target.
    before: Betrag,
    /// The ids of the call that name its item (`beleg_id`, `case_id`, ...).
    target: serde_json::Map<String, Value>,
}

impl Default for DecisionItem {
    fn default() -> Self {
        DecisionItem {
            command: "",
            kind: DecisionAmount::Sum,
            line: String::new(),
            amount: None,
            whole: false,
            before: Betrag::ZERO,
            target: Default::default(),
        }
    }
}

/// The ids of a payload that name what a decision concerns: every top-level `*_id` and the list
/// `belege`, never the key or the Mandant.
fn decision_target(payload: &Value) -> serde_json::Map<String, Value> {
    let mut t = serde_json::Map::new();
    for (k, v) in payload.as_object().into_iter().flatten() {
        let ids = match v {
            Value::Array(a) if k == "belege" => a.clone(),
            Value::String(_) if k.ends_with("_id") && !["key_id", "mandant_id", "account_id"].contains(&k.as_str()) => {
                vec![v.clone()]
            }
            _ => continue,
        };
        let ids: Vec<Value> = ids
            .into_iter()
            .filter(|x| x.as_str().is_some_and(|x| x.parse::<Uuid>().is_ok()))
            .collect();
        if !ids.is_empty() {
            t.insert(k.clone(), Value::Array(ids));
        }
    }
    t
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delegate {
    pub key_id: Uuid,
    pub granted_by: AccountId,
    pub granted_at: DateTime<Utc>,
    pub amount_limit: Option<Betrag>,
    /// The Inhaber's changes to the list of major decisions (those declared `DecisionAmount::Major`):
    /// taken off it, and added to it. A Command declared major later is on it.
    pub major_removed: Vec<String>,
    pub major_added: Vec<String>,
}

/// Step 1 (who may act on the target) and step 4 (the Freigaberichtlinie) of execution.
pub trait Policy: Send + Sync {
    /// Refuse with `not_found` when the Actor has no access, so a foreign target looks absent.
    fn admit<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
    ) -> BoxFuture<'a, Result<Access, Error>>;
    /// `payload` is the payload as sent (conditions of the Freigaberichtlinie read it; a refusal
    /// comes before validation, a decision counts only for a valid payload). `origin` is the
    /// origin the caller set on the call ([`Call::origin`]), for a Command run inside another one
    /// the outer call's, as it is logged; the dry run `command.check` passes the one it was given.
    /// A policy that approves a Command ahead of time for one process of a caller binds the
    /// approval to it.
    ///
    /// `command.batch` is asked once for itself, with a null payload and before validation: a
    /// refusal stops the whole batch, `Ok` approves nothing (each item is asked as its own call),
    /// and the transaction is rolled back, so consume nothing and do nothing outside it.
    fn decide<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        entry: &'a Entry,
        payload: &'a Value,
        origin: Option<&'a Origin>,
    ) -> BoxFuture<'a, Result<Decision, Error>>;
    /// Whether a counted limit of the installation leaves room for this Command (ADR 0054), asked
    /// after `decide` and validation, also before a person is asked. The one refusal a replay of a
    /// stored Command (same Actor, target, Command, key and payload) passes: it is not asked then,
    /// and the first result comes back. Only for limits that count; what an Actor may do is refused
    /// by `admit` and `decide`, which every replay passes first. It only checks: it writes nothing.
    /// Required, so that a policy around another one hands it on rather than dropping its limits; a
    /// policy without limits answers `Ok(())`.
    fn limit<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        entry: &'a Entry,
        payload: &'a Value,
    ) -> BoxFuture<'a, Result<(), Error>>;
    /// Whether the Freigaberichtlinie lets this Actor give the Freigabe of a filing (a Command
    /// marked "human Inhaber only" of Freigabeklasse `filing`) although it is no human of the
    /// Mandant. The rule is data (D-260); the shipped policy has no such row, so only a human of
    /// the Mandant gives a Freigabe.
    fn freigabe_ohne_menschen<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        let _ = (db, actor, target);
        Box::pin(async { Ok(false) })
    }
    /// Whether this Actor decides on the facts of the books for the person ([`Ctx::decides_as_person`]):
    /// an API-Schlüssel the Inhaber granted the class `decision`. None for every other Actor and by
    /// default, so a policy without the rule keeps every such decision with a person.
    fn delegate<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
    ) -> BoxFuture<'a, Result<Option<Delegate>, Error>> {
        let _ = (db, actor, target);
        Box::pin(async { Ok(None) })
    }
    /// Whether a standing approval of the Mandant gives this Actor the Freigabe of a Command marked
    /// `STANDING_APPROVAL` in place of the person (false by default).
    fn standing_approval<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        let _ = (db, actor, target);
        Box::pin(async { Ok(false) })
    }
    /// Whether the Actor may run a query: the capabilities a team member's Zugriff holds (payroll
    /// queries need "Sieht Lohn"). Queries are never asked or logged; a missing right refuses.
    fn abfrage_erlaubt<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        entry: &'a Entry,
    ) -> BoxFuture<'a, Result<(), Error>> {
        let _ = (db, actor, target, entry);
        Box::pin(async { Ok(()) })
    }
    /// Of the areas of the app this build does not offer (`installation.links` `nicht_angeboten`),
    /// those still not offered to this Actor on this target: a build opens an area per Mandant
    /// here. All of them by default.
    fn areas_not_offered<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        areas: Vec<String>,
    ) -> BoxFuture<'a, Result<Vec<String>, Error>> {
        let _ = (db, actor, target);
        Box::pin(async { Ok(areas) })
    }
    /// Whether an Event of the target, with this payload, may reach the Actor (one the Actor is
    /// admitted to): the agent runtime gets only what the same Actor reads with `event.poll`.
    /// Required, so that a policy around another one hands it on rather than letting every Event
    /// through.
    fn event_visible<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        payload: &'a Value,
    ) -> BoxFuture<'a, Result<bool, Error>>;
    /// Of these entries, the names the Actor could ever execute on the target; a Command that
    /// only needs a human's confirmation stays visible. Filters the MCP tools. One call per list,
    /// so an implementation reads what it needs once.
    fn visible<'a>(
        &'a self,
        db: &'a mut PgConnection,
        actor: &'a Actor,
        target: Target,
        entries: Vec<&'a Entry>,
    ) -> BoxFuture<'a, Vec<&'static str>> {
        let _ = (db, target);
        let v = entries
            .into_iter()
            .filter(|e| (!e.human_inhaber_only || matches!(actor, Actor::Human { .. })) && e.run_by.admits(actor))
            .map(|e| e.name)
            .collect();
        Box::pin(async move { v })
    }
}

/// Until sessions and the Freigaberichtlinie as data exist: a human is taken as the Inhaber and
/// allowed; every other Actor is asked.
pub struct HumansOnly;

impl Policy for HumansOnly {
    fn admit<'a>(
        &'a self,
        _: &'a mut PgConnection,
        actor: &'a Actor,
        _: Target,
    ) -> BoxFuture<'a, Result<Access, Error>> {
        let access = if matches!(actor, Actor::Human { .. }) {
            Access::Inhaber
        } else {
            Access::Other
        };
        Box::pin(async move { Ok(access) })
    }
    fn decide<'a>(
        &'a self,
        _: &'a mut PgConnection,
        actor: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a Value,
        _: Option<&'a Origin>,
    ) -> BoxFuture<'a, Result<Decision, Error>> {
        let d = if matches!(actor, Actor::Human { .. }) {
            Decision::Allow
        } else {
            Decision::AskHuman
        };
        Box::pin(async move { Ok(d) })
    }
    fn event_visible<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Value,
    ) -> BoxFuture<'a, Result<bool, Error>> {
        Box::pin(async { Ok(true) })
    }
    fn limit<'a>(
        &'a self,
        _: &'a mut PgConnection,
        _: &'a Actor,
        _: Target,
        _: &'a Entry,
        _: &'a Value,
    ) -> BoxFuture<'a, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }
}

pub use decuma_ports::runtime::Origin;

/// Refuses an origin outside the limits of [`Origin`] (`validation`).
pub fn check_origin(o: &Origin) -> Result<(), Error> {
    let text = |t: &str, max: usize| {
        !t.trim().is_empty() && t.chars().count() <= max && !t.chars().any(|c| c.is_control() || format_zeichen(c))
    };
    let kind = !o.kind.is_empty()
        && o.kind.len() <= 40
        && o.kind
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if kind && text(&o.id, 200) && text(&o.display_name, 120) {
        return Ok(());
    }
    Err(validation(
        "origin: kind is 1 to 40 of a-z, 0-9 and _, id 1 to 200 and display_name 1 to 120 characters without control characters",
        "origin: kind hat 1 bis 40 Zeichen aus a-z, 0-9 und _, id 1 bis 200 und display_name 1 bis 120 Zeichen ohne Steuerzeichen.",
    ))
}

/// An invisible format character (Unicode category Cf: bidi controls, zero-width characters), which
/// could make a display name read as something else.
pub fn format_zeichen(c: char) -> bool {
    matches!(c as u32,
        0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x180E | 0x200B..=0x200F
        | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD
        | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F)
}

/// Names an origin may not take: what the Verlauf calls a person or the installation, and the
/// people of the Mandant (its persons and Gesellschafter), so no program reads as one of them.
async fn origin_reserviert(db: &mut PgConnection, target: Target, o: &Origin) -> Result<(), Error> {
    let norm = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let name = norm(&o.display_name);
    let mut personen: Vec<String> = vec![];
    if let Target::Mandant(m) = target {
        personen = sqlx::query_scalar(
            "select vorname || ' ' || nachname from person where mandant_id = $1
             union select name from gesellschafter where mandant_id = $1",
        )
        .bind(m.0)
        .fetch_all(db)
        .await?;
    }
    const RESERVIERT: &[&str] = &[
        "du",
        "dich",
        "ich",
        "you",
        "me",
        "inhaber",
        "inhaberin",
        "owner",
        "system",
        "eine person",
        "a person",
    ];
    if RESERVIERT.contains(&name.as_str())
        || personen
            .iter()
            .map(|p| norm(p))
            .any(|p| !p.is_empty() && name.contains(&p))
    {
        return Err(validation(
            "origin: display_name is reserved or the name of a person of the Mandant; name the program itself",
            "origin: display_name ist vergeben oder der Name einer Person des Mandanten; nenne das Programm selbst.",
        ));
    }
    Ok(())
}

/// One call of a Command or query.
#[derive(Clone, Debug)]
pub struct Call {
    pub actor: Actor,
    pub session: Option<Uuid>,
    pub address: Option<String>,
    pub sprache: Sprache,
    pub target: Target,
    pub name: String,
    pub payload: Value,
    pub idempotency_key: Option<String>,
    pub begruendung: Option<String>,
    /// Set by the caller; stored with the log entry of the Command and of every Command it runs.
    pub origin: Option<Origin>,
}

pub const SECRET_PLACEHOLDER: &str = "[secret]";

/// Replaces the named top-level fields unless they are null.
pub fn redact(v: &Value, secret: &[&str]) -> Value {
    let mut v = v.clone();
    if let Value::Object(map) = &mut v {
        for f in secret {
            if let Some(x) = map.get_mut(*f).filter(|x| !x.is_null()) {
                *x = Value::String(SECRET_PLACEHOLDER.into());
            }
        }
    }
    v
}

/// Opens a transaction with the row-level security setting of the target.
pub async fn begin(pool: &PgPool, target: Target) -> Result<Transaction<'static, Postgres>, Error> {
    match target {
        Target::Mandant(m) => decuma_store::begin_mandant(pool, m).await,
        Target::Account(a) => decuma_store::begin_account(pool, a).await,
        Target::Installation => pool.begin().await.map_err(Into::into),
    }
    .map_err(|e| Error::new(Code::Internal, e.to_string()))
}

/// How long one Command waited for and held the chain lock, over its runs.
#[derive(Default)]
struct LockTime {
    runs: u32,
    wait: std::time::Duration,
    since: Option<std::time::Instant>,
    total: std::time::Duration,
}

impl LockTime {
    fn ended(&mut self) {
        if let Some(t) = self.since.take() {
            self.total += t.elapsed();
        }
    }
    fn held(&self) -> std::time::Duration {
        self.total
    }
}

#[derive(Clone)]
pub struct Executor {
    pub registry: Arc<Registry>,
    pub pool: PgPool,
    pub clock: Arc<dyn Clock>,
    pub policy: Arc<dyn Policy>,
    pub services: Arc<Services>,
}

impl Executor {
    fn lookup(&self, call: &Call, kind: Kind) -> Result<&Entry, Error> {
        let entry = self
            .registry
            .get(&call.name)
            .filter(|e| e.kind == kind)
            .ok_or_else(|| {
                Error::new(
                    Code::UnknownCommand,
                    format!("unknown {kind:?}: {}", call.name).to_lowercase(),
                )
                .de(format!("Das gibt es nicht: {}", call.name))
            })?;
        if matches!(call.actor, Actor::Anonymous) && !entry.public {
            return Err(Error::new(Code::NotAuthenticated, "sign in or give an API-Schlüssel")
                .de("Melde dich an oder gib einen API-Schlüssel an."));
        }
        if entry.scope != call.target.scope() {
            return Err(Error::new(
                Code::Validation,
                format!("{} acts on a {:?}", entry.name, entry.scope).to_lowercase(),
            )
            .de("Dieser Aufruf wirkt auf einen anderen Bereich (Mandant, Account oder Installation)."));
        }
        Ok(entry)
    }

    /// Executes a Command: admit, lock the chain, policy, validate, idempotency, limit, handler,
    /// log entry, Events, commit. A refusal or failure is recorded as an attempt instead.
    pub async fn execute(&self, call: Call) -> Result<Value, Error> {
        if call.name == batch::NAME {
            self.lookup(&call, Kind::Command)?;
            return self.batch(call, false).await;
        }
        self.execute_one(call, None).await
    }

    /// One item of a batch, executed like a Command of its own.
    pub(crate) async fn execute_item(&self, call: Call, batch: &batch::Batch) -> Result<Value, Error> {
        self.execute_one(call, Some(batch)).await
    }

    async fn execute_one(&self, mut call: Call, batch: Option<&batch::Batch>) -> Result<Value, Error> {
        let entry = self.lookup(&call, Kind::Command)?;
        if let Some(o) = &call.origin {
            check_origin(o)?;
        }
        betrag::normalisieren(entry.payload_schema, &mut call.payload)?;
        betrag::check_money_amounts(entry.payload_schema, &call.payload)?;
        let asks = Arc::new(ask::Asks::new(self, call.target));
        let mut zeit = LockTime::default();
        let mut result = loop {
            let result = self.try_execute(entry, &call, batch, &asks, &mut zeit).await;
            if !asks.pending() {
                break result;
            }
            if let Err(e) = self.settle(call.target, &asks).await {
                break Err(e);
            }
        };
        asks.release();
        self.abandoned(&asks, result.is_ok()).await;
        if let (Err(e), Some(vormerken)) = (&result, entry.bei_nachfrage)
            && e.code == Code::NeedsHuman
            && !matches!(
                call.actor,
                Actor::Human { .. } | Actor::System { .. } | Actor::Anonymous
            )
        {
            result = Box::pin(self.execute_one(
                Call {
                    actor: Actor::System {
                        name: "richtlinie".into(),
                    },
                    name: vormerken.into(),
                    payload: serde_json::json!({ "actor": call.actor, "payload": call.payload }),
                    idempotency_key: None,
                    ..call.clone()
                },
                None,
            ))
            .await
            .and_then(|v| {
                let id = v["bestaetigung_id"].as_str().unwrap_or_default().to_string();
                Err(Error::new(
                    Code::NeedsHuman,
                    format!("This needs the confirmation of a human ({})", entry.name),
                )
                .de("Das braucht die Bestätigung eines Menschen.")
                .next(format!(
                    "A person confirms the pending confirmation {id} (confirmation.accept)."
                ))
                .next_de(format!(
                    "Ein Mensch bestätigt die offene Bestätigung {id} unter Zu erledigen."
                )))
            });
        }
        let outcome = match &result {
            Ok(_) => "ok",
            Err(e) => e.code.as_str(),
        };
        tracing::info!(
            command = entry.name,
            actor = call.actor.kind(),
            outcome,
            runs = zeit.runs,
            wait_ms = zeit.wait.as_millis() as u64,
            held_ms = zeit.held().as_millis() as u64,
            "command"
        );
        if let Err(e) = &result
            && !matches!(e.code, Code::NotFound | Code::NotAuthenticated | Code::Busy)
            && !matches!(call.actor, Actor::Anonymous)
        {
            self.record_attempt(entry, &call, truncate(self.clock.now()), e).await;
        }
        result
    }

    async fn try_execute(
        &self,
        entry: &Entry,
        call: &Call,
        batch: Option<&batch::Batch>,
        asks: &Arc<ask::Asks>,
        zeit: &mut LockTime,
    ) -> Result<Value, Error> {
        zeit.runs += 1;
        asks.run();
        let r = self.run_locked(entry, call, batch, asks, zeit).await;
        zeit.ended();
        r
    }

    async fn run_locked(
        &self,
        entry: &Entry,
        call: &Call,
        batch: Option<&batch::Batch>,
        asks: &Arc<ask::Asks>,
        zeit: &mut LockTime,
    ) -> Result<Value, Error> {
        let vor = std::time::Instant::now();
        let first = first_turn(entry, call);
        let _first = turn::within(first, turn::limit(&self.services)).await?;
        let _turn = turn::within(call.target, turn::limit(&self.services)).await?;
        let mut tx = begin(&self.pool, call.target).await?;
        let access = self.policy.admit(&mut tx, &call.actor, call.target).await?;
        if let Some(o) = &call.origin {
            origin_reserviert(&mut tx, call.target, o).await?;
        }
        if !first.id().is_nil() {
            chain::lock(&mut tx, first, turn::limit(&self.services)).await?;
        }
        // An anonymous call (registration, sign-in) learns its Account in the handler.
        if !call.target.id().is_nil() {
            chain::lock(&mut tx, call.target, turn::limit(&self.services)).await?;
            zeit.wait += vor.elapsed();
            zeit.since = Some(std::time::Instant::now());
        }
        // After the wait: a Command that waited is not older than what it waited for.
        let now = truncate(self.clock.now());
        let payload = redact(&call.payload, entry.secret);
        let geprueft = pruefen(
            self.policy.as_ref(),
            &self.pool,
            &self.services,
            &mut tx,
            access,
            call,
            entry,
            now,
        )
        .await?;
        let mut ctx = self.ctx(tx, call, now, self.services.clone(), false);
        ctx.books_belege = entry.books_belege;
        if let Geprueft::Wiederholung(first) = geprueft {
            if let (Some(b), Some(key)) = (batch, &call.idempotency_key) {
                let of: Option<Uuid> = sqlx::query_scalar(
                    "select batch_id from command_log where command = $1 and idempotency_key = $2 and actor = $3",
                )
                .bind(entry.name)
                .bind(key)
                .bind(sqlx::types::Json(&call.actor))
                .fetch_one(ctx.db())
                .await?;
                b.replayed(of);
            }
            return (entry.replayed)(first, &mut ctx).await;
        }
        if let Some(b) = batch {
            ctx.nested = true;
            ctx.in_batch(entry, &call.payload, b).await?;
        }
        if let Geprueft::Fragen = geprueft {
            return Err(needs_confirmation(entry, &call.payload));
        }
        ctx.asks = Some(asks.clone());
        ctx.delegate = self.delegate_of(&mut ctx, call).await?;
        ctx.decision_item = Some(Self::decision_item_of(&mut ctx, entry, &call.payload).await?);
        let out = (entry.run)(call.payload.clone(), &mut ctx).await;
        if asks.pending() {
            // Released before the port is asked; what the handler made of it does not count.
            ctx.tx.rollback().await?;
            return Err(ask::suspended());
        }
        let out = out.map_err(|e| ctx.name_limit(e))?;
        ctx.audit_delegation(entry)?;
        let Ctx {
            mut tx,
            events,
            target,
            log,
            warnungen,
            ..
        } = ctx;
        let out = with_warnings(out, warnungen);
        if log {
            let log_seq = chain::append(
                &mut tx,
                target,
                &chain::Fields {
                    at: now,
                    actor: &call.actor,
                    command: entry.name,
                    payload: &payload,
                    result: &redact(&out, entry.secret),
                    freigabeklasse: entry.freigabeklasse,
                    begruendung: call.begruendung.as_deref(),
                    origin: call.origin.as_ref(),
                    batch: batch.map(|b| b.id),
                },
                call.idempotency_key.as_deref().map(|k| {
                    let t = self.services.get::<secret_store::SecretStore>().ok();
                    (k, payload_digest(t.as_deref(), entry.secret, k, &call.payload))
                }),
            )
            .await?;
            outbox::insert(&mut tx, target, log_seq, now, events).await?;
        }
        tx.commit().await?;
        Ok(out)
    }

    /// The grant of an API-Schlüssel to decide for the person, asked of the policy once per call.
    /// The item of a call by default: its Command, the amount the payload names (a part of its
    /// item), counted with what earlier delegated calls decided on the same ids.
    async fn decision_item_of(ctx: &mut Ctx, entry: &Entry, payload: &Value) -> Result<DecisionItem, Error> {
        let target = decision_target(payload);
        let ids: Vec<String> = target
            .values()
            .flat_map(|v| v.as_array().cloned().unwrap_or_default())
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
        let before = match &ctx.delegate {
            Some(d) if d.amount_limit.is_some() && !ids.is_empty() => sqlx::query_scalar::<_, Option<Betrag>>(
                "select sum(abs((e.payload->>'amount')::numeric)) from event e
                  where e.type = 'decision.delegated' and (e.payload->>'partial')::boolean
                    and exists (select 1 from jsonb_each(e.payload->'target') t, jsonb_array_elements_text(t.value) x
                                 where x = any($1))",
            )
            .bind(&ids)
            .fetch_one(&mut *ctx.tx)
            .await?
            .unwrap_or_default(),
            _ => Betrag::ZERO,
        };
        Ok(DecisionItem {
            command: entry.name,
            kind: entry.decision_amount,
            line: entry.name.to_string(),
            amount: (entry.betrag)(payload),
            whole: false,
            before,
            target,
        })
    }

    async fn delegate_of(&self, ctx: &mut Ctx, call: &Call) -> Result<Option<Delegate>, Error> {
        if !matches!(call.actor, Actor::ApiSchluessel { .. }) {
            return Ok(None);
        }
        self.policy.delegate(&mut ctx.tx, &call.actor, call.target).await
    }

    fn ctx(
        &self,
        tx: Transaction<'static, Postgres>,
        call: &Call,
        now: DateTime<Utc>,
        services: Arc<Services>,
        dry_run: bool,
    ) -> Ctx {
        Ctx {
            tx,
            registry: self.registry.clone(),
            policy: self.policy.clone(),
            services,
            pool: self.pool.clone(),
            actor: call.actor.clone(),
            target: call.target,
            now,
            clock: self.clock.clone(),
            session: call.session,
            address: call.address.clone(),
            sprache: call.sprache,
            log: true,
            idempotency_key: call.idempotency_key.clone(),
            origin: call.origin.clone(),
            dry_run,
            batch: None,
            nested: false,
            books_belege: false,
            events: Vec::new(),
            warnungen: Vec::new(),
            begruendung: call.begruendung.clone(),
            asks: None,
            delegate: None,
            delegated: Default::default(),
            asked: Default::default(),
            major: Default::default(),
            decision_item: None,
            memo: None,
        }
    }

    /// The dry run of a Command (`dry_run: true` on REST and MCP): the checks of executing it
    /// (payload, marks, second factor, Freigaberichtlinie, Begründung), then, unless one of them
    /// refuses, its handler in a transaction that is always rolled back, with the ports in their
    /// dry-run form ([`DryRunServices`]: no mail, no provider call, no transmission). Nothing is
    /// logged, no Event or confirmation is written, no idempotency key is used. The answer is a
    /// [`surface::Pruefung`]: what executing would answer now, with the handler's `output` (its
    /// warnings inside) or its refusal. When the policy asks a person, the answer is
    /// `braucht_menschen` with where to confirm, and no `output`. A read-only Command
    /// (`READ_ONLY`: its output is its effect, an export) has no dry run.
    pub async fn dry_run(&self, call: Call) -> Result<Value, Error> {
        if call.name == batch::NAME {
            self.lookup(&call, Kind::Command)?;
            return self.batch(call, true).await;
        }
        self.dry_run_one(call, None).await
    }

    /// The dry run of one item of a batch.
    pub(crate) async fn dry_run_item(&self, call: Call, batch: &batch::Batch) -> Result<Value, Error> {
        self.dry_run_one(call, Some(batch)).await
    }

    async fn dry_run_one(&self, mut call: Call, batch: Option<&batch::Batch>) -> Result<Value, Error> {
        let entry = self.lookup(&call, Kind::Command)?;
        // Sign-in and registration count failed attempts; a dry run must not bypass that.
        if matches!(call.actor, Actor::Anonymous) || entry.scope == Scope::Installation {
            return Err(Error::new(
                Code::Validation,
                format!(
                    "{} has no dry run: it needs a signed-in caller on a Mandant or Account",
                    entry.name
                ),
            )
            .de(format!(
                "{} hat keinen Probelauf: er braucht eine Anmeldung auf einem Mandanten oder Account.",
                entry.name
            ))
            .next("Execute it without dry_run.")
            .next_de("Führe ihn ohne dry_run aus."));
        }
        // A read-only Command's output is its effect (an export): only executing hands it out, logged.
        if entry.read_only {
            return Err(Error::new(
                Code::Validation,
                format!("{} has no dry run: what it returns is its result", entry.name),
            )
            .de(format!(
                "{} hat keinen Probelauf: was er zurückgibt, ist sein Ergebnis.",
                entry.name
            ))
            .next("Execute it without dry_run.")
            .next_de("Führe ihn ohne dry_run aus."));
        }
        if let Some(o) = &call.origin {
            check_origin(o)?;
        }
        betrag::normalisieren(entry.payload_schema, &mut call.payload)?;
        betrag::check_money_amounts(entry.payload_schema, &call.payload)?;
        let dry = self.services.get::<DryRunServices>().map_err(|_| {
            Error::new(Code::NotAllowed, "this installation offers no dry run of handlers")
                .de("Diese Installation bietet keinen Probelauf.")
                .next("Check the call with command.check.")
                .next_de("Prüfe den Aufruf mit command.check.")
        })?;
        let services = Arc::new((dry.0)(&self.services));
        let _turn = turn::within(call.target, turn::limit(&self.services)).await?;
        let now = truncate(self.clock.now());
        let res = async {
            let mut tx = begin(&self.pool, call.target).await?;
            let access = self.policy.admit(&mut tx, &call.actor, call.target).await?;
            if let Some(o) = &call.origin {
                origin_reserviert(&mut tx, call.target, o).await?;
            }
            let first = first_turn(entry, &call);
            if !first.id().is_nil() {
                chain::lock(&mut tx, first, turn::limit(&self.services)).await?;
            }
            chain::lock(&mut tx, call.target, turn::limit(&self.services)).await?;
            let geprueft = pruefen(
                self.policy.as_ref(),
                &self.pool,
                &self.services,
                &mut tx,
                access,
                &call,
                entry,
                now,
            )
            .await?;
            let mut ctx = self.ctx(tx, &call, now, services, true);
            ctx.books_belege = entry.books_belege;
            if let Geprueft::Wiederholung(first) = geprueft {
                return (entry.replayed)(first, &mut ctx).await;
            }
            if let Some(b) = batch {
                ctx.nested = true;
                ctx.in_batch(entry, &call.payload, b).await?;
            }
            // Held for a person: the verdict only, never what the handler would return.
            if let Geprueft::Fragen = geprueft {
                return Err(needs_confirmation(entry, &call.payload));
            }
            ctx.delegate = self.delegate_of(&mut ctx, &call).await?;
            ctx.decision_item = Some(Self::decision_item_of(&mut ctx, entry, &call.payload).await?);
            let out = (entry.run)(call.payload.clone(), &mut ctx)
                .await
                .map_err(|e| ctx.name_limit(e))?;
            ctx.audit_delegation(entry)?;
            let Ctx { tx, warnungen, .. } = ctx;
            tx.rollback().await?;
            // A secret the handler made (a key, a link) never existed: it is not shown.
            Ok(with_warnings(redact(&out, entry.secret), warnungen))
        }
        .await;
        tracing::info!(command = entry.name, actor = call.actor.kind(), "dry run");
        let sprache = call.sprache;
        let pruefung = |e: &Error, output: Option<Value>| surface::Pruefung {
            ergebnis: if e.code == Code::NeedsHuman {
                surface::Ergebnis::BrauchtMenschen
            } else {
                surface::Ergebnis::Abgelehnt
            },
            freigabeklasse: entry.freigabeklasse,
            code: Some(e.code.as_str().into()),
            detail: Some(e.detail(sprache).into()),
            next_step: Some(e.next_step(sprache).into()).filter(|s: &String| !s.is_empty()),
            handler_ran: true,
            output,
        };
        let p = match res {
            Ok(out) => surface::Pruefung {
                ergebnis: surface::Ergebnis::Ausfuehrbar,
                freigabeklasse: entry.freigabeklasse,
                code: None,
                detail: None,
                next_step: None,
                handler_ran: true,
                output: Some(out),
            },
            // Not checked at all.
            Err(e) if e.code == Code::Busy => return Err(e),
            Err(e) => pruefung(&e, None),
        };
        serde_json::to_value(p).map_err(internal)
    }

    async fn record_attempt(&self, entry: &Entry, call: &Call, now: DateTime<Utc>, e: &Error) {
        let (prefix, col, _) = call.target.sql();
        let res = async {
            let mut tx = begin(&self.pool, call.target).await?;
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "insert into {prefix}command_attempt (id, {col}, at, actor, command, payload, begruendung, code, message, message_de)
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)"
            )))
            .bind(Uuid::new_v4())
            .bind(call.target.id())
            .bind(now)
            .bind(sqlx::types::Json(&call.actor))
            .bind(entry.name)
            .bind(redact(&call.payload, entry.secret))
            .bind(&call.begruendung)
            .bind(e.code.as_str())
            .bind(&e.message)
            .bind(&e.message_de)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok::<_, Error>(())
        }
        .await;
        if let Err(err) = res {
            tracing::warn!(command = entry.name, error = %err, "attempt not recorded");
        }
    }

    /// Runs a query: admit, validate, handler, in a read-only transaction; nothing is logged.
    pub async fn query(&self, mut call: Call) -> Result<Value, Error> {
        let entry = self.lookup(&call, Kind::Query)?;
        // RUN_BY holds for a query as for a Command, before the policy and the handler.
        check_run_by(entry, &call.actor)?;
        betrag::normalisieren(entry.payload_schema, &mut call.payload)?;
        betrag::check_money_amounts(entry.payload_schema, &call.payload)?;
        let mut tx = begin(&self.pool, call.target).await?;
        sqlx::query("set transaction read only").execute(&mut *tx).await?;
        self.policy.admit(&mut tx, &call.actor, call.target).await?;
        self.policy
            .abfrage_erlaubt(&mut tx, &call.actor, call.target, entry)
            .await?;
        (entry.validate)(&call.payload)?;
        let mut ctx = Ctx {
            tx,
            registry: self.registry.clone(),
            policy: self.policy.clone(),
            services: self.services.clone(),
            pool: self.pool.clone(),
            actor: call.actor,
            target: call.target,
            now: self.clock.now(),
            clock: self.clock.clone(),
            session: call.session,
            address: call.address,
            sprache: call.sprache,
            log: false,
            idempotency_key: None,
            origin: None,
            dry_run: false,
            batch: None,
            nested: false,
            books_belege: false,
            events: Vec::new(),
            warnungen: Vec::new(),
            begruendung: None,
            asks: None,
            delegate: None,
            delegated: Default::default(),
            asked: Default::default(),
            major: Default::default(),
            decision_item: None,
            memo: Some(Default::default()),
        };
        let mut payload = call.payload;
        let format = payload.get("format").and_then(Value::as_str).map(str::to_string);
        if matches!(format.as_deref(), Some("xlsx" | "pdf")) {
            payload["format"] = Value::String("csv".into());
        }
        let von_bis = (payload.get("von").cloned(), payload.get("bis").cloned());
        let out = (entry.run)(payload, &mut ctx).await;
        let out = match (out, format.as_deref()) {
            (Ok(v), Some(f @ ("csv" | "xlsx" | "pdf"))) => datei_anfuegen(&mut ctx, entry.name, f, von_bis, v).await,
            (o, _) => o,
        };
        ctx.tx.rollback().await?;
        out.map(|v| with_warnings(v, ctx.warnungen))
    }
}

/// The most rows an export may hold (`DECUMA_EXPORT_MAX_ROWS`, default 20000).
fn export_max() -> usize {
    std::env::var("DECUMA_EXPORT_MAX_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20_000)
}

/// Adds `datei` (the CSV, Excel or PDF file of the rows in `csv`) to a query result.
async fn datei_anfuegen(
    ctx: &mut Ctx,
    name: &str,
    format: &str,
    (von, bis): (Option<Value>, Option<Value>),
    mut v: Value,
) -> Result<Value, Error> {
    let Some(csv) = v.get("csv").and_then(Value::as_str).map(str::to_string) else {
        return Ok(v);
    };
    let rows = export::read_csv(&csv);
    if rows.len().saturating_sub(1) > export_max() {
        return Err(Error::new(
            Code::Conflict,
            format!(
                "the export has {} rows, more than the limit of {}",
                rows.len() - 1,
                export_max()
            ),
        )
        .de(format!(
            "Der Export hat {} Zeilen, mehr als die Grenze von {}.",
            rows.len() - 1,
            export_max()
        ))
        .next("Narrow the period, or use the full export (mandant.export).")
        .next_de("Zeitraum verkleinern oder den vollständigen Export verwenden"));
    }
    let mandant: Option<String> = match ctx.target {
        Target::Mandant(m) => {
            sqlx::query_scalar("select anzeigename from mandant where mandant_id = $1")
                .bind(m.0)
                .fetch_optional(ctx.db())
                .await?
        }
        _ => None,
    };
    let tag = |x: &Option<Value>| x.as_ref().and_then(Value::as_str).map(str::to_string);
    let zeitraum = match (tag(&von), tag(&bis)) {
        (None, None) => v.get("zeitraum").map(|z| {
            (
                z["von"].as_str().map(str::to_string),
                z["bis"].as_str().map(str::to_string),
            )
        }),
        (a, b) => Some((a, b)),
    };
    let deutsch = ctx.sprache == Sprache::De;
    let zeit = ctx
        .now
        .with_timezone(&ctx.zeitzone().0)
        .format("%Y-%m-%d %H:%M")
        .to_string();
    let mut kopf = vec![
        mandant.unwrap_or_default(),
        format!("{}: {name}", ctx.sprache.pick("Report", "Bericht")),
    ];
    let alle = ctx.sprache.pick("all", "alle").to_string();
    kopf.push(match zeitraum {
        Some((a, b)) => format!(
            "{}: {} {} {}",
            ctx.sprache.pick("Period", "Zeitraum"),
            a.unwrap_or_else(|| alle.clone()),
            ctx.sprache.pick("to", "bis"),
            b.unwrap_or_else(|| alle.clone())
        ),
        None => format!("{}: {alle}", ctx.sprache.pick("Period", "Zeitraum")),
    });
    kopf.push(format!("{}: {zeit}", ctx.sprache.pick("Exported", "Exportiert")));
    let kopf = export::Kopf { zeilen: kopf };
    let (bytes, medientyp) = match format {
        "xlsx" => (
            export::xlsx(&kopf, &rows),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        "pdf" => (export::pdf(&kopf, &rows, deutsch), "application/pdf"),
        _ => (csv.into_bytes(), "text/csv"),
    };
    use base64::Engine;
    v["file"] = serde_json::json!({
        "file_name": format!("{}.{format}", name.replace('.', "-")),
        "media_type": medientyp,
        "content": base64::engine::general_purpose::STANDARD.encode(bytes),
    });
    Ok(v)
}

/// Who executes it whatever the policy says (RUN_BY), enforced for every policy and surface and
/// inside another Command, not only in the handlers (security review of api-fix).
fn check_run_by(entry: &Entry, actor: &Actor) -> Result<(), Error> {
    if entry.run_by.admits(actor) {
        return Ok(());
    }
    Err(match entry.run_by {
        RunBy::Person | RunBy::Decision => Error::new(
            Code::NeedsHuman,
            format!("{} needs a person of the Mandant", entry.name),
        )
        .de("Das braucht einen Menschen des Mandanten.")
        .with_reason(entry)
        .next("A person of the Mandant does it in the app.")
        .next_de("Ein Mensch des Mandanten erledigt das in der App."),
        _ => Error::new(
            Code::NotAllowed,
            format!("{} is run by the installation only", entry.name),
        )
        .de("Das führt nur die Installation selbst aus."),
    })
}

/// What [`pruefen`] answers when nothing refuses.
pub(crate) enum Geprueft {
    /// The handler may run.
    Frei,
    /// The Freigaberichtlinie asks a person first.
    Fragen,
    /// A replay of a stored Command: its first result.
    Wiederholung(Value),
}

/// Steps 3 and 4 of execution for a Command: the mark "human Inhaber only", the second factor,
/// the Freigaberichtlinie's refusal, then validate, then its decision, and the Begründung an Agent
/// owes for every write; then the replay of an idempotency key and, for anything but a replay, the
/// limit (ADR 0054). Shared by [`Executor::execute`], its dry run and `command.check`, so all
/// answer alike.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn pruefen(
    policy: &dyn Policy,
    pool: &PgPool,
    services: &Services,
    db: &mut PgConnection,
    access: Access,
    call: &Call,
    entry: &Entry,
    now: DateTime<Utc>,
) -> Result<Geprueft, Error> {
    let durch_richtlinie = entry.human_inhaber_only
        && entry.freigabeklasse == Some(Freigabeklasse::Filing)
        && !matches!(call.actor, Actor::Human { .. } | Actor::Anonymous)
        && policy
            .freigabe_ohne_menschen(&mut *db, &call.actor, call.target)
            .await?;
    let durch_richtlinie = durch_richtlinie
        || (entry.human_inhaber_only
            && entry.standing_approval
            && matches!(call.actor, Actor::ApiSchluessel { .. })
            && policy.standing_approval(&mut *db, &call.actor, call.target).await?);
    // A decision of the Inhaber (a repair, RunBy::Decision): a key the Inhaber let decide for her
    // passes the mark; its handler still asks who decides (the amount limit).
    let durch_richtlinie = durch_richtlinie
        || (entry.human_inhaber_only
            && entry.run_by == RunBy::Decision
            && matches!(call.actor, Actor::ApiSchluessel { .. })
            && policy.delegate(&mut *db, &call.actor, call.target).await?.is_some());
    if entry.human_inhaber_only && !durch_richtlinie && !access.human_inhaber_only_passes(&call.actor, entry) {
        return Err(human_only_refusal(entry, &call.actor, access, &call.payload));
    }
    // A person's call through REST, CLI or MCP carries a session; one without is the
    // installation acting on a person's behalf (the seed), which no one can send from outside.
    step_up(pool, entry, &call.actor, call.session, now).await?;
    check_run_by(entry, &call.actor)?;
    // Who may not run this Command hears so before anything about its payload, on every surface;
    // the decision reads the payload only once it is valid (validation leaves it unchanged).
    let entscheidung = policy
        .decide(
            &mut *db,
            &call.actor,
            call.target,
            entry,
            &call.payload,
            call.origin.as_ref(),
        )
        .await?;
    (entry.validate)(&call.payload)?;
    // The caller turns it into `needs_human` (needs_confirmation).
    if entscheidung == Decision::AskHuman {
        policy
            .limit(&mut *db, &call.actor, call.target, entry, &call.payload)
            .await?;
        return Ok(Geprueft::Fragen);
    }
    if matches!(call.actor, Actor::Agent { .. }) && call.begruendung.as_deref().is_none_or(|b| b.trim().is_empty()) {
        return Err(Error::new(
            Code::Validation,
            format!("{} by an Agent needs a Begründung", entry.name),
        )
        .de(format!("{} braucht als Agent eine Begründung.", entry.name))
        .next("Say in begruendung why you issue this Command; it is stored in the Verlauf.")
        .next_de("Schreib in begruendung, warum du diesen Befehl gibst; das steht im Verlauf."));
    }
    let frueher = match wiederholung(&mut *db, services, entry, call).await {
        Ok(Some(first)) => return Ok(Geprueft::Wiederholung(first)),
        // A failed read is no refusal of the key: nothing more runs in this transaction.
        Err(e) if e.code == Code::Internal => return Err(e),
        r => r,
    };
    // The limit before a key's own refusal: at the limit nothing says the key is in use.
    policy
        .limit(&mut *db, &call.actor, call.target, entry, &call.payload)
        .await?;
    frueher?;
    Ok(Geprueft::Frei)
}

pub(crate) fn needs_confirmation(entry: &Entry, payload: &Value) -> Error {
    let e = Error::new(
        Code::NeedsHuman,
        format!("This needs the confirmation of a human ({})", entry.name),
    )
    .de("Das braucht die Bestätigung eines Menschen.");
    let Some(ort) = entry.freigabe_ort else { return e };
    // `{field}` in the screen is replaced by that payload field.
    let mut ort = ort.to_string();
    if let (Some(a), Some(b)) = (ort.find('{'), ort.find('}')) {
        let wert = payload
            .get(&ort[a + 1..b])
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        ort.replace_range(a..=b, &wert);
    }
    e.next(format!("Nothing was sent. A person confirms on the screen {ort}"))
        .next_de(format!(
            "Nichts wurde gesendet. Ein Mensch bestätigt im Bildschirm {ort}"
        ))
}

/// The refusal of a Command marked "human Inhaber only" for an Actor that does not pass it.
/// Whether the Account has its second factor on. Reads the Account table of the open layer
/// (decuma-mandant) in a transaction of its own, as the Account.
/// [`Command::ACCOUNT_FIRST`]; else the installation, which has no turn.
fn first_turn(entry: &Entry, call: &Call) -> Target {
    match call.actor {
        Actor::Human { account_id } if entry.account_first => Target::Account(account_id),
        _ => Target::Installation,
    }
}

/// How long a code of the second factor covers the marked Commands of the session that showed it.
pub const STEP_UP_VALIDITY: chrono::Duration = chrono::Duration::minutes(15);

fn zweiter_faktor_fehlt(entry: &Entry) -> Error {
    Error::new(
        Code::SecondFactorRequired,
        format!("This needs the second factor, and it is not set up ({})", entry.name),
    )
    .de("Das braucht den zweiten Faktor, und er ist nicht eingerichtet.")
    .next("Set up the second factor (account.second_factor.set_up), then repeat this.")
    .next_de("Richte den zweiten Faktor ein, dann wiederhole es.")
}

/// The refusal of a marked step without a current code in the session: the person confirms one.
pub fn second_factor_stale(what: &str) -> Error {
    Error::new(
        Code::SecondFactorRequired,
        format!("This needs a current code of your second factor ({what})"),
    )
    .de("Das braucht einen aktuellen Code deines zweiten Faktors.")
    .next("Confirm a code of your authenticator app (session.confirm_second_factor), then repeat this.")
    .next_de("Bestätige einen Code deiner Authenticator-App, dann wiederhole es.")
}

/// The second factor of a person's session (ADR 0036).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecondFactor {
    /// Not set up for the Account.
    Off,
    /// On, but the session showed no code within `STEP_UP_VALIDITY`.
    Stale,
    /// On, with a code of this session within `STEP_UP_VALIDITY`.
    Fresh,
}

/// Reads the Account table and the session of the open layer (decuma-mandant) in a transaction of
/// its own, as the Account.
pub async fn second_factor(
    pool: &PgPool,
    account: AccountId,
    session: Uuid,
    now: DateTime<Utc>,
) -> Result<SecondFactor, Error> {
    let mut tx = begin(pool, Target::Account(account)).await?;
    let row: Option<(bool, Option<DateTime<Utc>>)> = sqlx::query_as(
        "select a.totp_aktiv, s.second_factor_at from account a
         left join sitzung s on s.id = $2 and s.account_id = a.account_id where a.account_id = $1",
    )
    .bind(account.0)
    .bind(session)
    .fetch_optional(&mut *tx)
    .await?;
    Ok(match row {
        Some((true, Some(am))) if am > now - STEP_UP_VALIDITY => SecondFactor::Fresh,
        Some((true, _)) => SecondFactor::Stale,
        _ => SecondFactor::Off,
    })
}

/// Refuses a marked Command (`ZWEITER_FAKTOR`, `STEP_UP`) of a person's session without the second
/// factor or without a code within `STEP_UP_VALIDITY`. Programs, and calls without a session
/// (the installation on a person's behalf), are not asked here.
async fn step_up(
    pool: &PgPool,
    entry: &Entry,
    actor: &Actor,
    session: Option<Uuid>,
    now: DateTime<Utc>,
) -> Result<(), Error> {
    let (Actor::Human { account_id }, Some(session)) = (actor, session) else {
        return Ok(());
    };
    if !(entry.zweiter_faktor || entry.step_up) {
        return Ok(());
    }
    match second_factor(pool, *account_id, session, now).await? {
        SecondFactor::Fresh => Ok(()),
        SecondFactor::Stale => Err(second_factor_stale(entry.name)),
        SecondFactor::Off => Err(zweiter_faktor_fehlt(entry)),
    }
}

fn human_only_refusal(entry: &Entry, actor: &Actor, access: Access, payload: &Value) -> Error {
    let filing = entry.freigabeklasse == Some(Freigabeklasse::Filing);
    let meldung = payload.get("meldung").and_then(Value::as_str);
    // A team member without the Freigabe capability asks the Inhaber for it.
    if filing && matches!(actor, Actor::Human { .. }) && matches!(access, Access::Zugriff { .. }) {
        let wo = meldung
            .map(|m| format!(" (#/steuern/{m}/freigabe)"))
            .unwrap_or_default();
        return Error::new(
            Code::NeedsHuman,
            format!(
                "This needs the Inhaber or a team member allowed to give a Freigabe ({})",
                entry.name
            ),
        )
        .de("Das braucht den Inhaber oder eine Person mit dem Recht zur Freigabe.")
        .next(format!("Ask the Inhaber for the Freigabe (release.request){wo}."))
        .next_de(format!("Freigabe anfragen{wo}"));
    }
    // The Freigabe of a filing by an API-Schlüssel, a Regel or the Agent: a human must do it,
    // whatever the policy says (needs_human). Other human-only Commands stay not_allowed.
    let (code, en, de) = if matches!(actor, Actor::Human { .. }) || !filing {
        (
            Code::NotAllowed,
            "This is for the human Inhaber only",
            "Das darf nur der Inhaber selbst ausführen",
        )
    } else {
        (
            Code::NeedsHuman,
            "This needs the human Inhaber in person",
            "Das braucht den Inhaber selbst",
        )
    };
    // A person never reads the Command name (D-262): it stands in brackets for agents only.
    let mut e = Error::new(code, format!("{en} ({})", entry.name)).de(format!("{de}."));
    if !matches!(actor, Actor::Human { .. }) {
        e = e.with_reason(entry);
    }
    // The team, the Tarif, deleting and transferring the Mandant stay with the Inhaber.
    if entry.nur_inhaber && matches!(access, Access::Zugriff { .. }) {
        e = e
            .next("The Inhaber decides this.")
            .next_de("Das legt der Inhaber fest.");
    }
    if let Some(m) = meldung {
        e = e
            .next(format!(
                "The Inhaber gives the Freigabe in person on the Freigabe screen: #/steuern/{m}/freigabe"
            ))
            .next_de(format!(
                "Der Inhaber gibt die Freigabe selbst im Freigabe-Bildschirm: #/steuern/{m}/freigabe"
            ));
    } else if let Some(ort) = entry.freigabe_ort {
        // Another step only a person takes (the Anwenden of an Umstieg): its screen.
        e = e
            .next(format!("A person of the Mandant does this step on its screen: {ort}"))
            .next_de(format!("Diesen Schritt machst du selbst, als Mensch: {ort}"));
    }
    e
}

/// Puts the warnings of a Command or query into the result (the one place for every surface: REST,
/// MCP, CLI): after the field `warnings` an object result has already, or around any other result
/// as `{"result": ..., "warnings": [...]}`. Each gets `next_command` when its text names a Command
/// or query. Without warnings the result is unchanged.
fn with_warnings(out: Value, warnungen: Vec<Warnung>) -> Value {
    let mut out = match out {
        Value::Object(map) => Value::Object(map),
        other if warnungen.is_empty() => return other,
        other => serde_json::json!({ "result": other }),
    };
    let neu = serde_json::to_value(warnungen).expect("warnings serialise");
    let Value::Array(neu) = neu else { unreachable!() };
    if !neu.is_empty() && !out["warnings"].is_array() {
        out["warnings"] = Value::Array(Vec::new());
    }
    if let Some(alle) = out.get_mut("warnings").and_then(Value::as_array_mut) {
        // A warning the result carries already (a query that returns its warnings as a field) is
        // not repeated.
        for w in neu {
            match alle
                .iter_mut()
                .find(|e| e["code"] == w["code"] && e["text"] == w["text"])
            {
                Some(e) if e.get("next_command").is_none() && w.get("next_command").is_some() => {
                    e["next_command"] = w["next_command"].clone()
                }
                Some(_) => {}
                None => alle.push(w),
            }
        }
        for w in alle.iter_mut().filter(|w| w.get("next_command").is_none()) {
            if let Some(n) = w["text"].as_str().and_then(named_command) {
                w["next_command"] = n.into();
            }
        }
    }
    out
}

/// The hash idempotency compares: SHA-256 over the key and the unredacted payload (RFC 8785), so
/// another secret field under the same key is another payload. Stored with the log entry only.
pub(crate) fn payload_hash(key: &str, payload: &Value) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(key.as_bytes());
    h.update([0]);
    h.update(serde_jcs::to_vec(payload).expect("canonical JSON"));
    h.finalize().to_vec()
}

/// Secret payload fields that are documents, not credentials: long, so an unkeyed hash gives nothing
/// away. Every other secret field counts as guessable.
const DOCUMENTS: &[&str] = &["content", "message"];

fn has_credentials(secret: &[&str], payload: &Value) -> bool {
    secret
        .iter()
        .any(|f| !DOCUMENTS.contains(f) && payload.get(f).is_some_and(|v| !v.is_null()))
}

fn payload_mac(store: Option<&secret_store::SecretStore>, key: &str, payload: &Value) -> Option<Vec<u8>> {
    let mut data = key.as_bytes().to_vec();
    data.push(0);
    data.extend(serde_jcs::to_vec(payload).expect("canonical JSON"));
    store?.mac("idempotency", &data)
}

/// What is stored of the payload of an idempotency key: for a Command with secret fields a MAC under
/// the instance key. Without an instance key a payload with credentials stores what no payload
/// matches, so a repeat is refused rather than answered.
fn payload_digest(store: Option<&secret_store::SecretStore>, secret: &[&str], key: &str, payload: &Value) -> Vec<u8> {
    if secret.is_empty() {
        return payload_hash(key, payload);
    }
    payload_mac(store, key, payload).unwrap_or_else(|| {
        if has_credentials(secret, payload) {
            [Uuid::new_v4().into_bytes(), Uuid::new_v4().into_bytes()].concat()
        } else {
            payload_hash(key, payload)
        }
    })
}

/// Whether a repeated idempotency key came with the payload of its first use. Protective: what cannot
/// be shown equal (a lost or changed instance key, an entry without a hash of secret fields) is not.
/// An entry from before the MAC holds the SHA-256 of the whole payload and matches exactly it.
fn same_payload(
    store: Option<&secret_store::SecretStore>,
    secret: &[&str],
    key: &str,
    payload: &Value,
    stored: Option<&[u8]>,
    logged: &Value,
) -> bool {
    match stored {
        Some(h) => {
            h == payload_hash(key, payload)
                || (!secret.is_empty() && payload_mac(store, key, payload).is_some_and(|m| m == h))
        }
        // An entry from before any hash was stored: the log holds no secret to compare.
        None => !has_credentials(secret, payload) && *logged == redact(payload, secret),
    }
}

/// Idempotency (after the checks, before the handler): the first result of this key for this
/// Command and Actor, a conflict when the key came with another payload, a refusal when the
/// Command takes no key.
async fn wiederholung(
    tx: &mut PgConnection,
    services: &Services,
    entry: &Entry,
    call: &Call,
) -> Result<Option<Value>, Error> {
    let Some(key) = &call.idempotency_key else {
        return Ok(None);
    };
    let (prefix, col, _) = call.target.sql();
    if !entry.idempotent || matches!(call.actor, Actor::Anonymous) {
        return Err(Error::new(
            Code::Validation,
            format!("{} takes no Idempotency-Key without sign-in", entry.name),
        )
        .de(format!("{} nimmt ohne Anmeldung keinen Idempotency-Key.", entry.name))
        .next("Send the call without the Idempotency-Key header, or signed in.")
        .next_de("Sende den Aufruf ohne den Header Idempotency-Key oder angemeldet."));
    }
    let first: Option<(Value, Value, Option<Vec<u8>>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select payload, result, payload_hash from {prefix}command_log
         where {col} = $1 and command = $2 and idempotency_key = $3 and actor = $4"
    )))
    .bind(call.target.id())
    .bind(entry.name)
    .bind(key)
    .bind(sqlx::types::Json(&call.actor))
    .fetch_optional(&mut *tx)
    .await?;
    let t = services.get::<secret_store::SecretStore>().ok();
    let gleich = |logged: &Value, hash: &Option<Vec<u8>>| {
        same_payload(t.as_deref(), entry.secret, key, &call.payload, hash.as_deref(), logged)
    };
    match first {
        None => Ok(None),
        Some((logged, result, hash)) if gleich(&logged, &hash) => Ok(Some(wiederholt(result, call.sprache))),
        Some(_) => Err(Error::new(
            Code::IdempotencyConflict,
            "the idempotency key was used with another payload",
        )
        .de("Der Idempotency-Key wurde schon mit anderen Angaben benutzt.")),
    }
}

/// The first result of a repeated idempotency key, with the warning `dublette` that this request
/// arrived before (unless the first result carries one already): a caller that delivers the same
/// file again under the same key learns that it is a duplicate.
fn wiederholt(result: Value, sprache: Sprache) -> Value {
    let hat = result["warnings"]
        .as_array()
        .is_some_and(|w| w.iter().any(|w| w["code"] == "dublette"));
    if hat {
        return result;
    }
    let mut warnungen: Vec<Warnung> = serde_json::from_value(result["warnings"].clone()).unwrap_or_default();
    warnungen.push(Warnung {
        code: "dublette".into(),
        text: sprache
            .pick(
                "This request arrived before under the same idempotency key: this is the result of the first one, nothing was done again.",
                "Diese Anfrage kam unter demselben Idempotency-Key schon einmal: das ist das Ergebnis der ersten, nichts wurde erneut ausgeführt.",
            )
            .into(),
        next_command: None,
    });
    let mut out = result;
    if let Value::Object(map) = &mut out {
        map.remove("warnings");
    }
    with_warnings(out, warnungen)
}

/// The log stores microseconds; the hash is computed over the stored time.
fn truncate(t: DateTime<Utc>) -> DateTime<Utc> {
    DateTime::from_timestamp_micros(t.timestamp_micros()).expect("time in range")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A person in the web app never reads a header, a CLI command, a schema or a token; API,
    /// CLI and MCP callers keep the technical texts.
    /// A repeat is the same only when every field is, secret ones too; entries from before the MAC
    /// match exactly their payload; without the key of the first use nothing with a credential does.
    #[test]
    fn a_repeat_with_another_secret_never_matches() {
        let (t, other) = (
            secret_store::SecretStore::with_key([1; 32]),
            secret_store::SecretStore::with_key([2; 32]),
        );
        let secret: &[&str] = &["password", "content"];
        let p = serde_json::json!({ "a": 1, "password": "eins", "content": "x" });
        let q = serde_json::json!({ "a": 1, "password": "zwei", "content": "x" });
        let (logged, k) = (redact(&p, secret), "k");
        let same = |t: Option<&secret_store::SecretStore>, v: &Value, h: Option<&[u8]>| {
            same_payload(t, secret, k, v, h, &logged)
        };
        let mac = payload_digest(Some(&t), secret, k, &p);
        assert!(mac != payload_hash(k, &p) && same(Some(&t), &p, Some(&mac)));
        for (t, v) in [(Some(&t), &q), (Some(&other), &p), (None, &p), (None, &q)] {
            assert!(!same(t, v, Some(&mac)));
        }
        let keyless = payload_digest(None, secret, k, &p);
        for v in [&p, &q] {
            assert!(!same(None, v, Some(&keyless)) && !same(Some(&t), v, Some(&keyless)));
        }
        let before = payload_hash(k, &p);
        for t in [Some(&t), None] {
            assert!(same(t, &p, Some(&before)) && !same(t, &q, Some(&before)));
        }
        assert!(!same(Some(&t), &p, None) && !same(None, &q, None), "no hash: no replay");
        // A document alone keeps its repeat, with and without a key.
        let d = serde_json::json!({ "content": "x" });
        for t in [Some(&t), None] {
            let h = payload_digest(t, &["content"], k, &d);
            assert!(same_payload(t, &["content"], k, &d, Some(&h), &d));
        }
    }

    #[test]
    fn a_person_in_the_web_app_reads_no_technical_text() {
        for code in Code::ALL {
            for s in [Sprache::De, Sprache::En] {
                let (d, n) = code.fuer_menschen(s);
                assert!(!technisch(d) && !technisch(n), "{code:?} {s:?}: {d} {n}");
                let e = Error::new(code, "name the Decuma-Mandant header").de("Header fehlt");
                let (d, n) = e.texte(s, true);
                assert!(!technisch(d) && !technisch(n), "{code:?} {s:?}: {d} {n}");
                if code == Code::Internal {
                    // An internal error passes its text to no caller (it may quote the database).
                    assert_eq!(e.texte(s, false), (code.fuer_menschen(s).0, code.next_step(s)));
                } else {
                    assert_eq!(e.texte(s, false), (e.detail(s), e.next_step(s)), "API keeps it");
                }
            }
        }
        assert!(
            technisch(Code::Validation.next_step(Sprache::De)),
            "the API default stays precise"
        );
        let plain = Error::new(Code::Conflict, "taken").de("Schon vergeben.");
        assert_eq!(
            plain.texte(Sprache::De, true).0,
            "Schon vergeben.",
            "a plain detail stays"
        );
    }

    /// Every refusal names a next step in German and English: a code's default, or the
    /// Command's own, which wins; no em dash and no exclamation mark.
    #[test]
    fn every_refusal_names_a_next_step_in_both_languages() {
        for code in Code::ALL {
            for s in [Sprache::De, Sprache::En] {
                let step = Error::new(code, "x").next_step(s).to_string();
                assert!(!step.trim().is_empty(), "{code:?} has no next step in {s:?}");
                assert!(!step.contains('\u{2014}') && !step.contains('!'), "{code:?}: {step}");
            }
            assert_ne!(
                code.next_step(Sprache::De),
                code.next_step(Sprache::En),
                "{code:?} untranslated"
            );
        }
        let own = Error::new(Code::Conflict, "used")
            .de("benutzt")
            .next("request a new link");
        assert_eq!(
            own.next_step(Sprache::De),
            "request a new link",
            "English when no German is given"
        );
        let own = own.next_de("neuen Link anfordern");
        assert_eq!(
            (own.detail(Sprache::De), own.next_step(Sprache::De)),
            ("benutzt", "neuen Link anfordern")
        );
        assert_eq!(
            Sprache::from_accept_language("fr-FR, de-DE;q=0.8, en;q=0.5"),
            Some(Sprache::De)
        );
        assert_eq!(Sprache::from_tag("de_DE.UTF-8"), Some(Sprache::De));
    }
}

#[cfg(test)]
mod klassen_tests {
    use super::{Freigabeklasse, Sprache};

    #[test]
    fn class_names_are_the_words_of_the_app() {
        let strings = include_str!("../../../app/src/lib/strings.ts");
        for k in [
            Freigabeklasse::LedgerWrite,
            Freigabeklasse::Filing,
            Freigabeklasse::Money,
            Freigabeklasse::ExternalCommunication,
            Freigabeklasse::Sammelkorrektur,
            Freigabeklasse::Einreichung,
        ] {
            let code = serde_json::to_value(k).unwrap();
            let zeile = format!(
                "'klasse.{}': {{ de: '{}', en: '{}' }}",
                code.as_str().unwrap(),
                k.bezeichnung(Sprache::De),
                k.bezeichnung(Sprache::En)
            );
            assert!(strings.contains(&zeile), "{zeile}");
        }
    }
}

#[cfg(test)]
mod books_belege_tests {
    use super::refuses_unmarked;

    /// A release build fails closed too: only a person's call passes an unmarked path there.
    #[test]
    fn an_unmarked_booking_is_refused_in_both_builds() {
        for debug in [true, false] {
            assert!(refuses_unmarked(false, false, debug));
            assert!(!refuses_unmarked(true, false, debug));
        }
        assert!(refuses_unmarked(false, true, true) && !refuses_unmarked(false, true, false));
    }
}
