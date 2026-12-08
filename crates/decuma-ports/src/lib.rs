//! Ports: the small traits through which an installation reaches outside itself (ADR 0008). Mail,
//! transmission and the bank connection have open providers; the model ports (reading, decision,
//! Hinweise) and the agent-runtime port ship only their typed contracts and deterministic fakes,
//! the provider is the operator's (ADR 0049, ADR 0051, https://decuma.de/en/docs/developers/ports-hooks).

pub mod bank;
pub mod bescheid;
pub mod enable_banking;
pub mod eric;
pub mod runtime;

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One outgoing message, plain text, with optional files.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Nachricht {
    pub an: String,
    pub betreff: String,
    pub text: String,
    /// The one link the message carries, for the dev sink and the operator's log.
    pub link: Option<String>,
    /// The display name of the sender (the address is the installation's own).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absender_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antwort_an: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub anhaenge: Vec<Anhang>,
}

/// A file attached to a message; the dev sink shows name, type and size.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Anhang {
    pub name: String,
    pub medientyp: String,
    pub groesse: usize,
    #[serde(skip)]
    pub inhalt: Vec<u8>,
}

/// Sends mail. `Err` carries the mail server's answer when it refuses the message.
pub trait Post: Send + Sync {
    fn senden<'a>(&'a self, n: &'a Nachricht) -> BoxFuture<'a, Result<(), String>>;
    /// False for the operator's log: no mail reaches anyone.
    fn zustellt(&self) -> bool {
        true
    }
}

/// The mail port of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct Postausgang(pub Arc<dyn Post>);

/// Plain SMTP with any mail account.
pub struct Smtp {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    von: Mailbox,
}

impl Smtp {
    /// From the environment: `DECUMA_SMTP_HOST`, `DECUMA_SMTP_PORT`, `DECUMA_SMTP_ENCRYPTION`
    /// (`tls`, `starttls` (default) or `none`), `DECUMA_SMTP_USER`, `DECUMA_SMTP_PASSWORD`,
    /// `DECUMA_SMTP_FROM`. None when no host is set.
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::from_vars(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
    }

    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let Some(host) = var("DECUMA_SMTP_HOST") else {
            return Ok(None);
        };
        let err = |e: lettre::transport::smtp::Error| format!("DECUMA_SMTP_HOST: {e}");
        let mut b = match var("DECUMA_SMTP_ENCRYPTION").as_deref().unwrap_or("starttls") {
            "tls" => AsyncSmtpTransport::<Tokio1Executor>::relay(&host).map_err(err)?,
            "starttls" => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&host).map_err(err)?,
            "none" => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&host),
            other => {
                return Err(format!(
                    "DECUMA_SMTP_ENCRYPTION is tls, starttls or none, not {other:?}"
                ));
            }
        };
        if let Some(port) = var("DECUMA_SMTP_PORT") {
            b = b.port(
                port.parse()
                    .map_err(|_| format!("DECUMA_SMTP_PORT: {port:?} is no port"))?,
            );
        }
        if let Some(user) = var("DECUMA_SMTP_USER") {
            b = b.credentials(Credentials::new(user, var("DECUMA_SMTP_PASSWORD").unwrap_or_default()));
        }
        let von = var("DECUMA_SMTP_FROM").ok_or("DECUMA_SMTP_FROM is required with DECUMA_SMTP_HOST")?;
        let von = von.parse().map_err(|e| format!("DECUMA_SMTP_FROM: {e}"))?;
        Ok(Some(Self {
            transport: b.build(),
            von,
        }))
    }
}

impl Post for Smtp {
    fn senden<'a>(&'a self, n: &'a Nachricht) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let an: Mailbox = n.an.parse().map_err(|e| format!("recipient: {e}"))?;
            let von = match &n.absender_name {
                Some(name) => Mailbox::new(Some(name.clone()), self.von.email.clone()),
                None => self.von.clone(),
            };
            let mut b = Message::builder().from(von).to(an).subject(&n.betreff);
            if let Some(r) = &n.antwort_an {
                b = b.reply_to(r.parse().map_err(|e| format!("reply-to: {e}"))?);
            }
            let m = if n.anhaenge.is_empty() {
                b.header(ContentType::TEXT_PLAIN).body(n.text.clone())
            } else {
                let mut teile = MultiPart::mixed().singlepart(SinglePart::plain(n.text.clone()));
                for a in &n.anhaenge {
                    let typ = ContentType::parse(&a.medientyp).map_err(|e| e.to_string())?;
                    teile = teile.singlepart(Attachment::new(a.name.clone()).body(a.inhalt.clone(), typ));
                }
                b.multipart(teile)
            }
            .map_err(|e| e.to_string())?;
            self.transport.send(m).await.map(|_| ()).map_err(|e| e.to_string())
        })
    }
}

/// Without an SMTP server: the link goes to the operator's log (a self-hosted single user).
pub struct Protokoll;

impl Post for Protokoll {
    fn zustellt(&self) -> bool {
        false
    }
    fn senden<'a>(&'a self, n: &'a Nachricht) -> BoxFuture<'a, Result<(), String>> {
        tracing::warn!(an = %n.an, betreff = %n.betreff, link = n.link.as_deref().unwrap_or("-"), "no SMTP server configured; mail not sent");
        Box::pin(async { Ok(()) })
    }
}

/// The sink of `decuma dev` and the tests: keeps every message, listed by `GET /dev/post`.
/// Addresses set with `abweisen` are refused as a mail server would (`PUT /dev/post/abweisen`).
#[derive(Default)]
pub struct Sammler(Mutex<Vec<Nachricht>>, Mutex<Vec<String>>);

impl Sammler {
    pub fn liste(&self) -> Vec<Nachricht> {
        self.0.lock().expect("sink lock").clone()
    }
    pub fn abweisen(&self, an: &str) {
        self.1.lock().expect("sink lock").push(an.to_string());
    }
}

impl Post for Sammler {
    fn senden<'a>(&'a self, n: &'a Nachricht) -> BoxFuture<'a, Result<(), String>> {
        let abgewiesen = self.1.lock().expect("sink lock").contains(&n.an);
        if !abgewiesen {
            self.0.lock().expect("sink lock").push(n.clone());
        }
        Box::pin(async move {
            if abgewiesen {
                Err("550 5.1.1 mailbox unavailable (dev sink)".into())
            } else {
                Ok(())
            }
        })
    }
}

/// One page of a Beleg handed to the reading port: for a picture its prepared copy (deskewed,
/// cropped, contrast; ADR 0053), else the file as stored.
pub struct Seite {
    /// SHA-256 of `inhalt`, hex: the content hash. The same bytes always give the same hash, so a
    /// provider can recognise a page it has read before.
    pub hash: String,
    /// SHA-256 of the page as it was stored (`beleg.get` `pages[].hash`), hex; equal to `hash`
    /// when nothing was prepared.
    pub stored_hash: String,
    pub medientyp: String,
    pub inhalt: Vec<u8>,
}

/// What one call of a model port consumed, as the provider reports it, so that the embedding
/// product can meter it. Every field is the provider's own count; none is computed here.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Verbrauch {
    /// Billing units as the provider counts them (tokens, pages, calls).
    pub einheiten: u64,
    /// Cost as the provider reported it, in its billing currency.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kosten: Option<rust_decimal::Decimal>,
    /// The model (and version) that answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modell: Option<String>,
}

/// The answer of the reading port.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Lesergebnis {
    /// The `felder` object of a Belegdaten record (each field `{wert, zustand}`), or None when
    /// nothing could be read.
    pub felder: Option<serde_json::Value>,
    pub verbrauch: Option<Verbrauch>,
    /// What the provider understood beside the fields; `filled` (the default) behaves as a reading
    /// with fields only. Every value is typed and closed: the open layer writes every sentence a
    /// person reads, a provider never supplies user-facing text.
    pub outcome: ReadingOutcome,
}

/// The outcome of one reading, beside its fields.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ReadingOutcome {
    /// The fields are all there is.
    #[default]
    Filled,
    /// The one thing the provider could not settle: it becomes a question of the case; answering
    /// it writes the field and continues the case.
    Question(ReadingQuestion),
    /// The file is no business document: no Belegdaten are written, nothing is proposed.
    NotABeleg { reason: NotABelegKind },
    /// A page passed the quality gate but cannot be read (a fold over the amount, a cut edge): the
    /// Beleg stays unread and the person is asked to capture the page again.
    Recapture {
        /// 1-based.
        page: usize,
        /// A `CaptureProblem` code of the quality gate (`blurred`, `cut_off`, ...).
        problem: String,
    },
    /// Topics the software must point out and never decide, shown beside the fields.
    Flagged { flags: Vec<ReadingFlag> },
}

/// A question the reading could not settle, typed.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ReadingQuestion {
    pub kind: QuestionKind,
    /// The Belegdaten field it is about (`leistungsdatum`, `zeilen[0].kategorie`); the answer is
    /// written there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// The answers to choose from; each key is the value written to `field`.
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    /// The option key to preselect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed: Option<String>,
    /// The answer is typed in (what the law wants in words).
    #[serde(default)]
    pub free_text: bool,
    /// Topics to point out beside the question (an outcome that is flagged and asks).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<ReadingFlag>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum QuestionKind {
    SupplyDate,
    TaxAmount,
    Category,
    AssetKind,
    Hospitality,
    DocumentKind,
    /// An invoice names no time of the supply: the answers are legal choices the open layer
    /// defines (deduct with the day of the supply, wait for a corrected invoice, book without
    /// Vorsteuer; for a Kleinbetragsrechnung or a Fahrausweis the day only). `options` are ignored.
    MissingSupplyDate,
    /// The invoice names someone other than the Mandant as recipient: the three answers of the
    /// open layer (meant with another spelling, for us but made out to another, not for us).
    /// `options` are ignored.
    OtherRecipient,
    /// The day the Beleg was issued (`field` `belegdatum`): read in doubt, or not read on an
    /// invoice. For a date in digits whose order of day and month the Beleg does not fix, the
    /// options are both readings with their period and nothing is proposed; any other day can be
    /// typed in.
    IssueDate,
}

/// One answer of a reading question: the key is a value of the field, the texts are what the
/// Beleg shows (an amount, a date, a name).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct QuestionOption {
    pub key: String,
    pub text_de: String,
    pub text_en: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotABelegKind {
    PrivatePhoto,
    Advertising,
    EmptyPage,
    Other,
    /// A letter of a tax office or another authority.
    AuthorityLetter,
    DeliveryNote,
    OrderConfirmation,
    Contract,
}

/// What an installation's reader may know about the Mandant whose Beleg it reads, so that it can
/// point out a tax a Kleinunternehmer shows, or an issuer that is the Mandant itself. Nothing else
/// about the Mandant is handed to a provider.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct MandantContext {
    /// The Mandant applies § 19 UStG on the day of the reading.
    pub kleinunternehmer: bool,
    /// The Mandant's own names (display name, Betriebe).
    pub names: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ust_idnr: Option<String>,
}

/// A topic of the Beleg the software points out and never decides.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct ReadingFlag {
    pub code: FlagCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

/// The closed set of flags; each has its fixed sentence in the open layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FlagCode {
    /// The picture part of a hybrid invoice differs from its data. Not for rounding differences
    /// or a shortened presentation (Abschnitt 14c.1 Abs. 4a Satz 3 UStAE).
    ImagePartDiffers,
    /// A tax amount the issuer may not show.
    TaxShownWithoutBasis,
    UsefulLifeChoice,
    DescriptionTooVague,
    AlreadyPaid,
    HandwrittenAddition,
    InvoiceToRequest,
}

/// Why a reading failed. `Retryable`: the provider could not answer now (rate limited, busy,
/// unreachable, a timeout); the same Beleg may be read again later (`beleg.read_again`).
/// `Final`: the provider cannot read this Beleg. A plain text converts to `Final`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReadError {
    Retryable(String),
    Final(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Retryable(e) => write!(f, "retryable: {e}"),
            ReadError::Final(e) => f.write_str(e),
        }
    }
}

impl From<String> for ReadError {
    fn from(e: String) -> Self {
        ReadError::Final(e)
    }
}

impl From<&str> for ReadError {
    fn from(e: &str) -> Self {
        ReadError::Final(e.into())
    }
}

/// The OCR port: reads the fields of a Beleg. The open build ships only the fake of `decuma dev`;
/// a provider is the operator's (https://decuma.de/en/docs/developers/ports-hooks). `Err` is a reading that failed; the Beleg is then
/// stored unread, as without a provider, and the Event `beleg.reading_failed`
/// carries whether it is retryable.
pub trait Lesen: Send + Sync {
    fn lesen<'a>(&'a self, seiten: &'a [Seite]) -> BoxFuture<'a, Result<Lesergebnis, ReadError>>;
    /// The reading with what the reader may know about the Mandant; the open layer always calls
    /// this one. A provider that needs no context keeps the default.
    fn read_with_context<'a>(
        &'a self,
        seiten: &'a [Seite],
        _mandant: &'a MandantContext,
    ) -> BoxFuture<'a, Result<Lesergebnis, ReadError>> {
        self.lesen(seiten)
    }
    /// What the calls since the last time consumed, in the provider's own form: kept with the answer
    /// and handed to the embedding product in the transaction that uses it. None: not metered.
    fn metering(&self) -> Option<serde_json::Value> {
        None
    }
    /// What an answer depends on at the provider (its version, configuration): a kept answer is used
    /// under the same one only. None: this port never answers, nothing is kept or looked up.
    fn version(&self) -> Option<serde_json::Value> {
        Some(serde_json::Value::Null)
    }
}

/// The reading port of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct Lesung(pub Arc<dyn Lesen>);

/// The fake of `decuma dev` and the tests: answers with what was set for the hash of a Beleg's
/// first page, as stored or as prepared (`PUT /dev/lesung/{hash}`), else nothing; every call is
/// counted (`calls`); keeps every answer for `GET /dev/lesung`.
/// `verbrauch` is reported with every answer once set; a hash set with `scheitern` fails for good,
/// one set with `fail_retryable` fails retryably once (as a rate-limited provider), then answers.
#[derive(Default)]
pub struct LesungFake {
    antworten: Mutex<std::collections::HashMap<String, serde_json::Value>>,
    gelesen: Mutex<Vec<serde_json::Value>>,
    verbrauch: Mutex<Option<Verbrauch>>,
    scheitern: Mutex<Vec<String>>,
    retryable: Mutex<Vec<String>>,
    outcomes: Mutex<std::collections::HashMap<String, ReadingOutcome>>,
    calls: std::sync::atomic::AtomicUsize,
    context: Mutex<Option<MandantContext>>,
}

impl LesungFake {
    /// How often the port was asked.
    pub fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
    pub fn setzen(&self, hash: &str, felder: serde_json::Value) {
        self.antworten
            .lock()
            .expect("fake lock")
            .insert(hash.to_string(), felder);
    }
    pub fn gelesen(&self) -> Vec<serde_json::Value> {
        self.gelesen.lock().expect("fake lock").clone()
    }
    pub fn verbrauch(&self, v: Verbrauch) {
        *self.verbrauch.lock().expect("fake lock") = Some(v);
    }
    pub fn scheitern(&self, hash: &str) {
        self.scheitern.lock().expect("fake lock").push(hash.to_string());
    }
    pub fn fail_retryable(&self, hash: &str) {
        self.retryable.lock().expect("fake lock").push(hash.to_string());
    }
    /// The outcome answered beside the fields for the hash (`PUT /dev/lesung/{hash}` `outcome`).
    pub fn outcome(&self, hash: &str, o: ReadingOutcome) {
        self.outcomes.lock().expect("fake lock").insert(hash.to_string(), o);
    }
    /// The Mandant context of the last reading.
    pub fn last_context(&self) -> Option<MandantContext> {
        self.context.lock().expect("fake lock").clone()
    }
}

impl Lesen for LesungFake {
    fn read_with_context<'a>(
        &'a self,
        seiten: &'a [Seite],
        mandant: &'a MandantContext,
    ) -> BoxFuture<'a, Result<Lesergebnis, ReadError>> {
        *self.context.lock().expect("fake lock") = Some(mandant.clone());
        self.lesen(seiten)
    }
    fn lesen<'a>(&'a self, seiten: &'a [Seite]) -> BoxFuture<'a, Result<Lesergebnis, ReadError>> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let gesetzt = |s: &Seite| {
            let a = self.antworten.lock().expect("fake lock");
            let f = self.scheitern.lock().expect("fake lock");
            let r = self.retryable.lock().expect("fake lock");
            [&s.hash, &s.stored_hash]
                .into_iter()
                .find(|h| {
                    a.contains_key(*h)
                        || f.contains(h)
                        || r.contains(h)
                        || self.outcomes.lock().expect("fake lock").contains_key(*h)
                })
                .cloned()
        };
        let hash = seiten
            .first()
            .map(|s| gesetzt(s).unwrap_or_else(|| s.hash.clone()))
            .unwrap_or_default();
        if self.scheitern.lock().expect("fake lock").contains(&hash) {
            return Box::pin(async { Err(ReadError::Final("the reading failed (fake)".into())) });
        }
        {
            let mut r = self.retryable.lock().expect("fake lock");
            if let Some(i) = r.iter().position(|h| *h == hash) {
                r.remove(i);
                return Box::pin(async { Err(ReadError::Retryable("rate limited (fake)".into())) });
            }
        }
        let antwort = self.antworten.lock().expect("fake lock").get(&hash).cloned();
        if let Some(felder) = &antwort {
            self.gelesen
                .lock()
                .expect("fake lock")
                .push(serde_json::json!({ "hash": hash, "felder": felder }));
        }
        let verbrauch = self.verbrauch.lock().expect("fake lock").clone();
        let outcome = self
            .outcomes
            .lock()
            .expect("fake lock")
            .get(&hash)
            .cloned()
            .unwrap_or_default();
        Box::pin(async move {
            Ok(Lesergebnis {
                felder: antwort,
                verbrauch,
                outcome,
            })
        })
    }
}

/// A typed question for the decision port: one of a closed set of options, with the facts the
/// answer may use. The options are stable keys (an account number, a Kategorie key).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Frage {
    pub frage: String,
    pub optionen: Vec<String>,
    #[serde(default)]
    pub kontext: serde_json::Value,
    /// The reason codes an answer may name (which facts it rests on), a closed set like the
    /// options; a person reads a reason written from them, never a provider's own text.
    #[serde(default)]
    pub gruende: Vec<String>,
}

/// The provider's answer: a probability (or confidence) per option it names, 0 to 1.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Antwort {
    pub wahrscheinlichkeiten: std::collections::BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verbrauch: Option<Verbrauch>,
    /// Reason codes of the question's set; others are dropped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gruende: Vec<String>,
}

/// The decision port. A provider never books: its answer becomes a Vorschlag or a Rückfrage
/// (`entscheid`), never a default.
pub trait Entscheiden: Send + Sync {
    fn entscheiden<'a>(&'a self, frage: &'a Frage) -> BoxFuture<'a, Result<Antwort, String>>;
    /// What the calls since the last time consumed, in the provider's own form: kept with the answer
    /// and handed to the embedding product in the transaction that uses it. None: not metered.
    fn metering(&self) -> Option<serde_json::Value> {
        None
    }
    /// As [`Lesen::version`].
    fn version(&self) -> Option<serde_json::Value> {
        Some(serde_json::Value::Null)
    }
    /// The provider's calibration per question kind (`category`: the Kategorie of a line of a Beleg),
    /// measured on its own evaluations and production: what an Inhaber sees beside the threshold of
    /// automatic booking, and the threshold where he set none. None: nothing books alone unless the
    /// Inhaber sets a threshold.
    fn calibration(&self) -> Vec<Calibration> {
        vec![]
    }
}

/// The calibration of one question kind: at the score `threshold` the answers were right with
/// `precision` over `cases` cases, the Wilson lower bound (95 %) of that precision `wilson_lower`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Calibration {
    pub kind: String,
    pub threshold: f64,
    pub precision: f64,
    pub wilson_lower: f64,
    pub cases: u64,
    /// The provider's name for this calibration run.
    pub version: String,
}

/// What a question came to.
#[derive(Clone, Debug, PartialEq)]
pub enum Entscheid {
    /// One option of the set reached the threshold: it may become a Vorschlag.
    Gewaehlt {
        option: String,
        wahrscheinlichkeit: f64,
        /// The answer's reason codes that are in the question's set, each once.
        gruende: Vec<String>,
    },
    /// No option reached the threshold, the provider named none of the set, or it failed: a
    /// Rückfrage to the person. `beste`: the most probable option of the set below the threshold
    /// with its reason codes, which a Rückfrage may preselect for the person to confirm.
    Rueckfrage {
        grund: String,
        beste: Option<(String, Vec<String>)>,
    },
}

/// The decision port of the installation with its threshold, as a service of the command layer.
#[derive(Clone)]
pub struct Entscheidung {
    pub port: Arc<dyn Entscheiden>,
    pub schwelle: f64,
}

impl Entscheidung {
    /// Asks the provider; the verdict and what the call consumed.
    pub async fn fragen(&self, frage: &Frage) -> (Entscheid, Option<Verbrauch>) {
        match self.port.entscheiden(frage).await {
            Ok(a) => (entscheid(frage, &a, self.schwelle), a.verbrauch),
            Err(e) => (Entscheid::Rueckfrage { grund: e, beste: None }, None),
        }
    }
}

/// The most probable option of the set when it reaches `schwelle`, else a Rückfrage. Options
/// outside the set are ignored.
pub fn entscheid(frage: &Frage, a: &Antwort, schwelle: f64) -> Entscheid {
    let beste = a
        .wahrscheinlichkeiten
        .iter()
        .filter(|(o, p)| frage.optionen.contains(o) && p.is_finite())
        .max_by(|x, y| x.1.total_cmp(y.1));
    let mut gruende: Vec<String> = vec![];
    for g in &a.gruende {
        if frage.gruende.contains(g) && !gruende.contains(g) {
            gruende.push(g.clone());
        }
    }
    match beste {
        Some((o, &p)) if p >= schwelle => Entscheid::Gewaehlt {
            option: o.clone(),
            wahrscheinlichkeit: p,
            gruende,
        },
        Some((o, p)) => Entscheid::Rueckfrage {
            grund: format!("most probable option {o} at {p}, below the threshold {schwelle}"),
            beste: Some((o.clone(), gruende)),
        },
        None => Entscheid::Rueckfrage {
            grund: "the provider named no option of the set".into(),
            beste: None,
        },
    }
}

/// The fake of the tests: answers with what was set for a question text, else with nothing; an
/// answer queued with `danach` goes first, once. Keeps every question asked.
#[derive(Default)]
pub struct EntscheidungFake {
    je_frage: Mutex<std::collections::HashMap<String, Antwort>>,
    danach: Mutex<std::collections::VecDeque<Antwort>>,
    gefragt: Mutex<Vec<Frage>>,
    calibration: Mutex<Vec<Calibration>>,
}

impl EntscheidungFake {
    pub fn setzen(&self, frage: &str, a: Antwort) {
        self.je_frage.lock().expect("fake lock").insert(frage.to_string(), a);
    }
    /// The answer of the next question, whatever its text.
    pub fn danach(&self, a: Antwort) {
        self.danach.lock().expect("fake lock").push_back(a);
    }
    pub fn gefragt(&self) -> Vec<Frage> {
        self.gefragt.lock().expect("fake lock").clone()
    }
    pub fn kalibrieren(&self, c: Vec<Calibration>) {
        *self.calibration.lock().expect("fake lock") = c;
    }
}

impl Entscheiden for EntscheidungFake {
    fn entscheiden<'a>(&'a self, frage: &'a Frage) -> BoxFuture<'a, Result<Antwort, String>> {
        self.gefragt.lock().expect("fake lock").push(frage.clone());
        let a = self.danach.lock().expect("fake lock").pop_front().unwrap_or_else(|| {
            self.je_frage
                .lock()
                .expect("fake lock")
                .get(&frage.frage)
                .cloned()
                .unwrap_or_default()
        });
        Box::pin(async move { Ok(a) })
    }
    fn calibration(&self) -> Vec<Calibration> {
        self.calibration.lock().expect("fake lock").clone()
    }
}

/// One Hinweis a provider derived from reading a Beleg: a title, the norm, and the proposed
/// Angabe (`{art, bezug?, werte}` as `input.set` takes it). Its effect in euro is never the
/// provider's: the engine computes it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HinweisVorschlag {
    pub titel: String,
    pub norm: String,
    pub vorschlag: serde_json::Value,
}

/// The port for Hinweise from a reading (Privat 1): reads the pages of one Beleg of the
/// Einkommensteuererklärung of `jahr`, with the household's Angaben for context, and proposes
/// Hinweise. Open build: only the fake of `decuma dev`; a hosted or self-hosted provider with its
/// own model endpoint plugs in here. Without a provider only rule-computed Hinweise exist. `Err`
/// is a reading the provider refused or could not do, in words for the person.
pub trait HinweisQuelle: Send + Sync {
    fn hinweise<'a>(
        &'a self,
        jahr: i32,
        angaben: &'a serde_json::Value,
        seiten: &'a [Seite],
    ) -> BoxFuture<'a, Result<Vec<HinweisVorschlag>, String>>;
}

/// The Hinweis port of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct Hinweisquelle(pub Arc<dyn HinweisQuelle>);

/// The fake of `decuma dev` and the tests: answers with what was set for the hash of a Beleg's
/// first page (`PUT /dev/hinweisquelle/{hash}`), else no Hinweis.
#[derive(Default)]
pub struct HinweisquelleFake(Mutex<std::collections::HashMap<String, Vec<HinweisVorschlag>>>);

impl HinweisquelleFake {
    pub fn setzen(&self, hash: &str, hinweise: Vec<HinweisVorschlag>) {
        self.0.lock().expect("fake lock").insert(hash.to_string(), hinweise);
    }
}

impl HinweisQuelle for HinweisquelleFake {
    fn hinweise<'a>(
        &'a self,
        _: i32,
        _: &'a serde_json::Value,
        seiten: &'a [Seite],
    ) -> BoxFuture<'a, Result<Vec<HinweisVorschlag>, String>> {
        let hash = seiten.first().map(|s| s.hash.as_str()).unwrap_or_default();
        let antwort = self.0.lock().expect("fake lock").get(hash).cloned().unwrap_or_default();
        Box::pin(async move { Ok(antwort) })
    }
}

#[cfg(test)]
mod tests {
    use super::Smtp;

    #[test]
    fn smtp_configuration_from_the_environment() {
        let vars = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        assert!(Smtp::from_vars(vars(&[])).unwrap().is_none(), "no host, no SMTP");
        assert!(
            Smtp::from_vars(vars(&[("DECUMA_SMTP_HOST", "mail.example.com")])).is_err(),
            "sender required"
        );
        let bad = Smtp::from_vars(vars(&[
            ("DECUMA_SMTP_HOST", "mail.example.com"),
            ("DECUMA_SMTP_ENCRYPTION", "ssl"),
        ]));
        assert!(bad.is_err());
        let ok = Smtp::from_vars(vars(&[
            ("DECUMA_SMTP_HOST", "mail.example.com"),
            ("DECUMA_SMTP_ENCRYPTION", "tls"),
            ("DECUMA_SMTP_PORT", "2465"),
            ("DECUMA_SMTP_USER", "decuma"),
            ("DECUMA_SMTP_FROM", "Decuma <noreply@example.com>"),
        ]));
        assert!(ok.unwrap().is_some());
    }
}

/// The result of sending a released Meldungsstand on a way.
#[derive(Clone, Debug, PartialEq)]
pub enum Sendung {
    /// The way handed the Meldung to a person (by hand): the Übermittlung waits for the
    /// Transferticket. `protokoll` is what the way rendered.
    Begonnen { protokoll: serde_json::Value },
    Angenommen {
        transferticket: String,
        protokoll: serde_json::Value,
        /// The protocol file of the way (PDF), if it has one.
        datei: Option<Vec<u8>>,
    },
    Abgelehnt {
        grund: String,
        protokoll: serde_json::Value,
    },
    /// It may have left: nothing is sent again until a person resolved it (ADR 0055).
    Unklar {
        grund: String,
        protokoll: serde_json::Value,
    },
}

/// What a way is given: the released Meldungsstand and its input sheet, for an electronic way the
/// data set made from it, and for sending the Mandant's certificate.
#[derive(Clone, Copy)]
pub struct Auftrag<'a> {
    pub stand: &'a serde_json::Value,
    pub eingabeblatt: &'a serde_json::Value,
    pub datensatz: Option<&'a eric::DataSet>,
    pub zertifikat: Option<&'a eric::Certificate>,
}

/// A way to transmit a Meldung (ADR 0009, architecture section 7). The Freigabe check, the
/// storage of Transferticket and protocol and the change to übermittelt live above the port and
/// are the same for every way.
pub trait Uebermittlungsweg: Send + Sync {
    /// Stable name (`von_hand`).
    fn name(&self) -> &'static str;
    /// German label for the Freigabe screen.
    fn bezeichnung(&self) -> &'static str;
    /// The Meldungsarten it serves.
    fn meldungsarten(&self) -> &'static [&'static str];
    /// Set for a way that sends a data set itself with the Mandant's certificate, with the mode of
    /// the installation: the layer above commits the attempt before `senden` and its result after.
    fn electronic(&self) -> Option<eric::Mode> {
        None
    }
    /// Dry run on a released Meldungsstand; Err names what the way cannot take.
    fn pruefen<'a>(&'a self, a: Auftrag<'a>) -> BoxFuture<'a, Result<(), String>>;
    /// Sends the Meldungsstand.
    fn senden<'a>(&'a self, a: Auftrag<'a>) -> BoxFuture<'a, Sendung>;
}

/// "Von Hand in Mein ELSTER": sending renders the input sheet; the person types it into the
/// portal and enters the Transferticket.
pub struct VonHand;

impl Uebermittlungsweg for VonHand {
    fn name(&self) -> &'static str {
        "von_hand"
    }
    fn bezeichnung(&self) -> &'static str {
        "Über Mein ELSTER: von Hand"
    }
    fn meldungsarten(&self) -> &'static [&'static str] {
        &["umsatzsteuer_voranmeldung"]
    }
    fn pruefen<'a>(&'a self, _: Auftrag<'a>) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn senden<'a>(&'a self, a: Auftrag<'a>) -> BoxFuture<'a, Sendung> {
        Box::pin(async move {
            Sendung::Begonnen {
                protokoll: a.eingabeblatt.clone(),
            }
        })
    }
}

/// The ways of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct Uebermittlungswege(pub Vec<Arc<dyn Uebermittlungsweg>>);

/// A confirmation query of a foreign USt-IdNr. (§ 18e UStG; the fields of the eVATR interface of
/// the BZSt, kb umsatzsteuer/ust-idnr-pruefung.md). With `firmenname` and `ort` it is qualified.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Bestaetigungsanfrage {
    pub anfragende_ustid: String,
    pub angefragte_ustid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub firmenname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plz: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strasse: Option<String>,
}

/// The confirmation service. `Ok` is the record the service answered, unchanged (its `status`
/// decides, not the HTTP code); `Err` no answer (unreachable, timeout).
pub trait UstId: Send + Sync {
    fn abfragen<'a>(&'a self, a: &'a Bestaetigungsanfrage) -> BoxFuture<'a, Result<serde_json::Value, String>>;
}

/// The service and its name as the record states it (`fake`, `bzst`).
#[derive(Clone)]
pub struct UstIdPruefung(pub Arc<dyn UstId>, pub &'static str);

/// The fake of `decuma dev`: a number ending in `000` is not issued (evatr-2001), one ending in
/// `999` gets no answer; any other is valid, each sent field matching (A), the others not asked (C).
pub struct UstIdFake;

impl UstId for UstIdFake {
    fn abfragen<'a>(&'a self, a: &'a Bestaetigungsanfrage) -> BoxFuture<'a, Result<serde_json::Value, String>> {
        Box::pin(async move {
            if a.angefragte_ustid.ends_with("999") {
                return Err("no answer (fake)".into());
            }
            if a.angefragte_ustid.ends_with("000") {
                return Ok(serde_json::json!({ "id": "fake", "status": "evatr-2001" }));
            }
            let abgleich = |f: &Option<String>| if f.is_some() { "A" } else { "C" };
            Ok(serde_json::json!({
                "id": "fake",
                "status": "evatr-0000",
                "ergFirmenname": abgleich(&a.firmenname),
                "ergOrt": abgleich(&a.ort),
                "ergPlz": abgleich(&a.plz),
                "ergStrasse": abgleich(&a.strasse),
            }))
        })
    }
}
