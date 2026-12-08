//! The way `eric` (ADR 0055): a released Meldung through the official library with the Mandant's
//! own certificate. The library runs in its own process ([`Worker`]); `decuma dev` and the tests
//! have the [`Fake`].

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
pub use decuma_eric_worker::{
    Answer, Call, Finding, HERSTELLER_ID, HOME, MODE, Mode, Outcome, PLACEHOLDER, Request, SECONDS, attributes, blocks,
    sendable, texts, unix_now,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{Auftrag, BoxFuture, Sendung, Uebermittlungsweg};

/// The path of the worker (default: next to the running binary), or `unix:<path>` of a socket that
/// starts one per connection (a service unit of another user, https://decuma.de/en/docs/self-hosting).
pub const WORKER: &str = "DECUMA_ERIC_WORKER";
/// The directory of the journal, kept apart from the database and its backups ([`Journal`]).
pub const JOURNAL: &str = "DECUMA_ERIC_JOURNAL";
/// Where the operator publishes the privacy notice of the tax administration.
pub const NOTICE_URL: &str = "DECUMA_ERIC_NOTICE_URL";

/// The smallest release this product sends with: the one its data sets are checked with. The tax
/// administration itself takes 43: "Die Mindestversionserhöhung (auf das ERiC 43 November-Release)
/// ist am 27.04.2026 erfolgt" (ELSTER developer area, release page, retrieved 2026-11-24). Only the
/// major number is comparable: each library carries the build it was last built in.
pub const MIN_RELEASE: u32 = 45;

/// A data set of a Datenart, with the placeholder in place of the sender's number.
#[derive(Clone, Debug, PartialEq)]
pub struct DataSet {
    /// The library's name of Datenart and version (`UStVA_2026`).
    pub datenart: String,
    pub xml: String,
}

/// The Mandant's certificate for one call. No `Debug`.
pub struct Certificate {
    pub pkcs12: String,
    pub pin: String,
}

/// The worker, or its fake.
pub trait Eric: Send + Sync {
    /// Whether this installation transmits for real.
    fn mode(&self) -> Mode;
    /// Where the operator shows the privacy notice.
    fn notice_url(&self) -> Option<String>;
    /// Where live transmissions are written down outside the database; none: no live transmission.
    fn journal(&self) -> Option<Journal>;
    /// Never fails: what went wrong is an outcome class of the answer.
    fn call(&self, r: Request) -> BoxFuture<'_, Answer>;
}

/// The journal of live transmissions: one file per transmission before it is sent and one for its
/// answer, in a directory that is not restored with the database. A restored database does not know
/// what was sent after its backup; the journal does. It also keeps a Transferticket whose row could
/// not be written. Small files, written rarely, so plain blocking calls.
#[derive(Clone, Debug)]
pub struct Journal(PathBuf);

impl Journal {
    /// A directory of this user alone.
    pub fn open(dir: PathBuf) -> std::io::Result<Self> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        std::fs::create_dir_all(&dir)?;
        let m = std::fs::metadata(&dir)?;
        if m.uid() != decuma_eric_worker::own_uid() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        Ok(Self(dir))
    }

    /// Durable when it returns; a name is written once. The first one makes the directory of the Mandant.
    pub fn write(&self, mandant: &str, name: &str, v: &Value) -> std::io::Result<()> {
        std::fs::create_dir_all(self.0.join(mandant))?;
        self.add(mandant, name, v)
    }

    /// As [`Journal::write`], beside an entry that is there: the directory of a deleted Mandant never
    /// comes back.
    pub fn add(&self, mandant: &str, name: &str, v: &Value) -> std::io::Result<()> {
        use std::io::Write;
        let dir = self.0.join(mandant);
        let new = dir.join(format!(".{name}.new"));
        let mut f = std::fs::File::create(&new)?;
        f.write_all(v.to_string().as_bytes())?;
        f.sync_all()?;
        std::fs::hard_link(&new, dir.join(name))?;
        std::fs::remove_file(&new)?;
        std::fs::File::open(&dir)?.sync_all()?;
        std::fs::File::open(&self.0)?.sync_all()
    }

    /// What is written of a Mandant, by name; None: the file cannot be read. A directory that cannot be
    /// read is an error, never empty.
    pub fn read(&self, mandant: &str) -> std::io::Result<Vec<(String, Option<Value>)>> {
        let mut out = vec![];
        let entries = match std::fs::read_dir(self.0.join(mandant)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && self.0.is_dir() => return Ok(out),
            r => r?,
        };
        for e in entries {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') && name != COMPARED {
                let v = std::fs::read_to_string(e.path()).ok();
                out.push((name, v.and_then(|t| serde_json::from_str(&t).ok())));
            }
        }
        Ok(out)
    }

    /// The file `compared` the operator puts into the directory of a Mandant who compared every
    /// transmission with Mein ELSTER (the journal was lost): up to when, and when it was written.
    pub fn compared(&self, mandant: &str) -> std::io::Result<Option<(String, std::time::SystemTime)>> {
        let p = self.0.join(mandant).join(COMPARED);
        match std::fs::read_to_string(&p) {
            Ok(t) => Ok(Some((t.trim().to_string(), std::fs::metadata(&p)?.modified()?))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The id of the database this journal belongs to, of one Mandant ([`Journal::write`]).
    pub const IDENTITY: &str = "identity";

    /// With the deletion of the Mandant.
    pub fn remove(&self, mandant: &str) -> std::io::Result<()> {
        match std::fs::remove_dir_all(self.0.join(mandant)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

const COMPARED: &str = "compared";

/// How long after it was asked a worker may still begin to send.
pub const BEGIN: u64 = 90;

/// Transmissions at once.
const SENDING: usize = 2;

/// The installed worker, as a service of the command layer.
#[derive(Clone)]
pub struct Installed {
    pub worker: Arc<dyn Eric>,
    /// Transmissions under way; taken before the intent is recorded.
    pub slots: Arc<tokio::sync::Semaphore>,
}

impl Installed {
    pub fn new(worker: Arc<dyn Eric>) -> Self {
        Self {
            worker,
            slots: Arc::new(tokio::sync::Semaphore::new(SENDING)),
        }
    }

    /// For the stop of the server: none begins any more, and the ones under way get to their answer and
    /// its record. False when one did not in this time; its attempt is unknown and says so.
    pub async fn drain(&self, limit: Duration) -> bool {
        let all = self.slots.acquire_many(SENDING as u32);
        let done = tokio::time::timeout(limit, all)
            .await
            .is_ok_and(|r| r.map(|p| p.forget()).is_ok());
        self.slots.close();
        done
    }
}

fn text(a: &Answer) -> String {
    let t: Vec<String> = a.findings.iter().map(|f| format!("{}: {}", f.code, f.text)).collect();
    if t.is_empty() { "no text".into() } else { t.join("; ") }
}

/// The Übermittlungsweg on a worker.
pub struct Way(pub Arc<dyn Eric>);

impl Uebermittlungsweg for Way {
    fn name(&self) -> &'static str {
        "eric"
    }
    fn bezeichnung(&self) -> &'static str {
        "Direkt an ELSTER mit deinem Zertifikat"
    }
    fn meldungsarten(&self) -> &'static [&'static str] {
        &[
            "umsatzsteuer_voranmeldung",
            "zusammenfassende_meldung",
            "einkommensteuer",
        ]
    }
    fn electronic(&self) -> Option<Mode> {
        Some(self.0.mode())
    }
    fn pruefen<'a>(&'a self, a: Auftrag<'a>) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let d = a.datensatz.ok_or("no data set")?;
            let answer = self
                .0
                .call(Request::Validate {
                    datenart: d.datenart.clone(),
                    xml: d.xml.clone(),
                })
                .await;
            match answer.outcome {
                Outcome::Valid => Ok(()),
                _ => Err(text(&answer)),
            }
        })
    }
    fn senden<'a>(&'a self, a: Auftrag<'a>) -> BoxFuture<'a, Sendung> {
        Box::pin(async move {
            let (Some(d), Some(z)) = (a.datensatz, a.zertifikat) else {
                return Sendung::Abgelehnt {
                    grund: "no data set or no certificate".into(),
                    protokoll: Value::Null,
                };
            };
            let mode = self.0.mode();
            let answer = self
                .0
                .call(Request::Send {
                    mode,
                    not_after: decuma_eric_worker::unix_now() + BEGIN,
                    datenart: d.datenart.clone(),
                    xml: d.xml.clone(),
                    certificate: z.pkcs12.clone(),
                    pin: z.pin.clone(),
                })
                .await;
            // The first file is the protocol; a further one stays beside the answer.
            let (first, more) = match answer.protocol_pdfs.split_first() {
                Some((f, m)) => (Some(f), m),
                None => (None, &[][..]),
            };
            let datei = first.and_then(|p| base64::engine::general_purpose::STANDARD.decode(p).ok());
            let protokoll = json!({ "way": "eric", "mode": mode, "findings": answer.findings,
                "server_answer": answer.server_answer, "transferticket": answer.transferticket, "more_files": more });
            match (answer.outcome, &answer.transferticket) {
                (Outcome::Accepted, Some(t)) => Sendung::Angenommen {
                    transferticket: t.clone(),
                    protokoll,
                    datei,
                },
                (Outcome::Rejected | Outcome::Invalid | Outcome::Setup, _) => Sendung::Abgelehnt {
                    grund: text(&answer),
                    protokoll,
                },
                _ => Sendung::Unklar {
                    grund: text(&answer),
                    protokoll,
                },
            }
        })
    }
}

enum Endpoint {
    Program(PathBuf),
    Socket(PathBuf),
}

/// The worker process: one per call, two at a time.
pub struct Worker {
    endpoint: Endpoint,
    home: String,
    id: String,
    mode: Mode,
    notice: Option<String>,
    journal: Option<Journal>,
    /// Sending, and checking (`version`, `validate`, `certificate`): a queue of one never holds up the other.
    send: tokio::sync::Semaphore,
    check: tokio::sync::Semaphore,
    /// How long a call waits for its slot.
    wait: Duration,
    /// How long it may take: sending, checking.
    limit: Duration,
    check_limit: Duration,
    /// The release: kept for good once it answered (the library of a running server does not change), a
    /// failure for a minute.
    release: tokio::sync::Mutex<Option<(std::time::Instant, Answer)>>,
}

static NEXT: AtomicU64 = AtomicU64::new(0);

impl Worker {
    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let get = |k: &str| get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let home = get(HOME).filter(|h| h.starts_with('/')).ok_or(format!(
            "the flag eric needs {HOME}: FIX the absolute path of the unpacked library, https://decuma.de/en/docs/self-hosting"
        ))?;
        let id = get(HERSTELLER_ID)
            .filter(|i| decuma_eric_worker::id_ok(i))
            .ok_or(format!(
                "the flag eric needs {HERSTELLER_ID}: FIX your own number (five digits), https://decuma.de/en/docs/self-hosting"
            ))?;
        let endpoint = match get(WORKER) {
            Some(w) => match w.strip_prefix("unix:") {
                Some(s) => Endpoint::Socket(s.into()),
                None => Endpoint::Program(w.into()),
            },
            None => Endpoint::Program(
                std::env::current_exe()
                    .map_err(|e| e.to_string())?
                    .with_file_name("decuma-eric-worker"),
            ),
        };
        let (Endpoint::Program(p) | Endpoint::Socket(p)) = &endpoint;
        let there = match endpoint {
            Endpoint::Program(_) => p.is_file(),
            Endpoint::Socket(_) => p.exists(),
        };
        if !p.is_absolute() || !there {
            return Err(format!(
                "the ERiC worker is not at {}: FIX set {WORKER} to its absolute path, or to unix: and the path of its socket",
                p.display()
            ));
        }
        let mode = Mode::from_switch(get(MODE).as_deref())?;
        let journal = match get(JOURNAL) {
            Some(j) if j.starts_with('/') => Some(
                Journal::open(j.clone().into())
                    .map_err(|e| format!("{JOURNAL}: {j} is not a directory of this user: {e}"))?,
            ),
            Some(_) => return Err(format!("{JOURNAL} is not an absolute path")),
            None if mode == Mode::Live => {
                return Err(format!(
                    "{MODE}=live needs {JOURNAL}: FIX a directory on durable storage that is not restored with the database, https://decuma.de/en/docs/self-hosting"
                ));
            }
            None => None,
        };
        if !decuma_eric_worker::not_dumpable() {
            return Err("the process memory cannot be protected (PR_SET_DUMPABLE)".into());
        }
        sweep();
        Ok(Self {
            endpoint,
            home,
            id,
            mode,
            notice: get(NOTICE_URL),
            journal,
            send: tokio::sync::Semaphore::new(2),
            check: tokio::sync::Semaphore::new(2),
            wait: Duration::from_secs(5),
            limit: Duration::from_secs(SECONDS + 10),
            check_limit: Duration::from_secs(30),
            release: tokio::sync::Mutex::new(None),
        })
    }

    async fn over_socket(&self, path: &std::path::Path, request: &str) -> Result<Answer, (bool, &'static str)> {
        let mut s = tokio::net::UnixStream::connect(path)
            .await
            .map_err(|_| (false, "the ERiC worker does not answer on its socket"))?;
        // An incomplete request is not readable for the worker: nothing left.
        if s.write_all(request.as_bytes()).await.is_err() || s.shutdown().await.is_err() {
            return Err((false, "the ERiC worker ended before it read the request"));
        }
        let mut out = String::new();
        match s.take(64 << 20).read_to_string(&mut out).await {
            Ok(_) => serde_json::from_str(&out).map_err(|_| (true, "the answer of the ERiC worker is not readable")),
            Err(_) => Err((true, "the ERiC worker broke off")),
        }
    }

    async fn run(&self, request: &str, dir: &std::path::Path) -> Result<Answer, (bool, &'static str)> {
        let program = match &self.endpoint {
            Endpoint::Socket(path) => return self.over_socket(path, request).await,
            Endpoint::Program(p) => p,
        };
        let mut child = tokio::process::Command::new(program)
            .env_clear()
            .env(HOME, &self.home)
            .env(MODE, self.mode.as_str())
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| (false, "the ERiC worker does not start"))?;
        let (mut stdin, mut stdout) = (child.stdin.take(), child.stdout.take());
        let (Some(i), Some(o)) = (stdin.as_mut(), stdout.as_mut()) else {
            return Err((false, "no pipe to the ERiC worker"));
        };
        // An incomplete request is not readable for the worker: nothing left.
        if i.write_all(request.as_bytes()).await.is_err() || i.shutdown().await.is_err() {
            return Err((false, "the ERiC worker ended before it read the request"));
        }
        drop(stdin);
        let mut out = String::new();
        // The answer holds a protocol of a few hundred kB at most.
        let read = o.take(64 << 20).read_to_string(&mut out).await;
        let ended = child.wait().await;
        match (read, ended) {
            (Ok(_), Ok(s)) if s.success() => {
                serde_json::from_str(&out).map_err(|_| (true, "the answer of the ERiC worker is not readable"))
            }
            _ => Err((true, "the ERiC worker broke off")),
        }
    }
}

impl Eric for Worker {
    fn mode(&self) -> Mode {
        self.mode
    }
    fn notice_url(&self) -> Option<String> {
        self.notice.clone()
    }
    fn journal(&self) -> Option<Journal> {
        self.journal.clone()
    }
    fn call(&self, r: Request) -> BoxFuture<'_, Answer> {
        Box::pin(async move {
            if matches!(r, Request::Version) {
                // One asks; whoever comes meanwhile is told so instead of waiting with a connection.
                let Ok(mut known) = self.release.try_lock() else {
                    return Answer::with(Outcome::Setup, "worker", "the release is being read; try again");
                };
                if let Some((at, a)) = known.as_ref()
                    && (a.outcome == Outcome::Version || at.elapsed() < Duration::from_secs(60))
                {
                    return a.clone();
                }
                let a = self.once(Request::Version).await;
                *known = Some((std::time::Instant::now(), a.clone()));
                return a;
            }
            self.once(r).await
        })
    }
}

impl Worker {
    fn once(&self, r: Request) -> BoxFuture<'_, Answer> {
        Box::pin(async move {
            let sends = matches!(r, Request::Send { .. });
            // The Belegabruf talks to the server as a sending does; nothing it does is filed.
            let network = sends || matches!(r, Request::Fetch { .. });
            let setup = |t: &str| Answer::with(Outcome::Setup, "worker", t);
            let slots = if network { &self.send } else { &self.check };
            let Ok(Ok(_slot)) = tokio::time::timeout(self.wait, slots.acquire()).await else {
                return setup("the installation is busy; try again in a minute");
            };
            let limit = match r {
                Request::Send { .. } | Request::Fetch { .. } => self.limit,
                Request::Version => self.check_limit / 3,
                _ => self.check_limit,
            };
            let call = Call {
                hersteller_id: self.id.clone(),
                request: r,
            };
            let Ok(request) = serde_json::to_string(&call) else {
                return setup("request");
            };
            drop(call);
            let Some(dir) = PrivateDir::new() else {
                return setup("no private directory for the ERiC worker");
            };
            let done = tokio::time::timeout(limit, self.run(&request, &dir.0)).await;
            match done {
                Ok(Ok(a)) => a,
                Ok(Err((false, t))) => setup(t),
                Ok(Err((true, t))) if sends => Answer::with(Outcome::Unknown, "worker", t),
                Ok(Err((true, t))) => setup(t),
                Err(_) if sends => Answer::with(Outcome::Unknown, "worker", "the ERiC worker did not answer in time"),
                Err(_) => setup("the ERiC worker did not answer in time"),
            }
        })
    }
}

/// A new directory of mode 0700, removed with everything in it when it goes out of scope: after an
/// answer, a crash, a timeout, and when the call itself is dropped.
struct PrivateDir(PathBuf);

/// The directory of this service in the temporary directory: ours alone (mode 0700, own user, no
/// link), so that nobody else can put anything below it.
fn service_dir() -> Option<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let d = std::env::temp_dir().join(format!("decuma-eric-{}", decuma_eric_worker::own_uid()));
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&d);
    let m = std::fs::symlink_metadata(&d).ok()?;
    (m.is_dir() && m.mode() & 0o077 == 0 && m.uid() == decuma_eric_worker::own_uid()).then_some(d)
}

/// Removes what a killed server left behind: directories of processes that no longer exist.
fn sweep() {
    for e in service_dir()
        .into_iter()
        .flat_map(std::fs::read_dir)
        .flatten()
        .flatten()
    {
        let name = e.file_name().to_string_lossy().into_owned();
        let gone = name
            .split_once('-')
            .is_some_and(|(pid, _)| pid.parse::<u32>().is_ok() && !std::path::Path::new("/proc").join(pid).exists());
        if gone {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

impl PrivateDir {
    /// One that exists already is never used.
    fn new() -> Option<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let base = service_dir()?;
        (0..100).find_map(|_| {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let d = base.join(format!("{}-{n}", std::process::id()));
            std::fs::DirBuilder::new().mode(0o700).create(&d).ok().map(|()| Self(d))
        })
    }
}

impl Drop for PrivateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Fake {
    /// The directory of its journal.
    pub fn journal_dir(&self) -> PathBuf {
        self.journal
            .get_or_init(|| PrivateDir::new().expect("a directory"))
            .0
            .clone()
    }
}

/// A request the fake saw, without the secrets of `send`.
#[derive(Clone, Debug, PartialEq)]
pub enum Seen {
    Version,
    Validate(DataSet),
    Preview(DataSet),
    Send(Mode, DataSet),
    /// A Belegabruf: mode, IdNr, year.
    Fetch(Mode, String, i32),
}

/// The fake: answers what was queued, else accepts. It holds the data set against the same rules
/// as the worker, so a test that sends the wrong thing sees it.
#[derive(Default)]
pub struct Fake {
    pub live: std::sync::atomic::AtomicBool,
    /// Answers to `send`, first in first out.
    pub answers: Mutex<Vec<Answer>>,
    /// Answers to `validate`.
    pub verdicts: Mutex<Vec<Answer>>,
    pub seen: Mutex<Vec<Seen>>,
    /// Answers to `certificate`.
    pub certificates: Mutex<Vec<Answer>>,
    /// Answers to `fetch`; none queued: no Belege.
    pub fetches: Mutex<Vec<Answer>>,
    /// How long a `send` takes.
    pub delay: Mutex<Duration>,
    /// The release it says it has.
    pub release: Mutex<Option<&'static str>>,
    journal: std::sync::OnceLock<PrivateDir>,
}

impl Eric for Fake {
    fn mode(&self) -> Mode {
        if self.live.load(Ordering::SeqCst) {
            Mode::Live
        } else {
            Mode::Test
        }
    }
    fn notice_url(&self) -> Option<String> {
        Some("https://example.com/notice".into())
    }
    fn journal(&self) -> Option<Journal> {
        Journal::open(self.journal_dir()).ok()
    }
    fn call(&self, r: Request) -> BoxFuture<'_, Answer> {
        Box::pin(async move {
            let next = |q: &Mutex<Vec<Answer>>| {
                let mut q = q.lock().expect("fake lock");
                (!q.is_empty()).then(|| q.remove(0))
            };
            let saw = |s: Seen| self.seen.lock().expect("fake lock").push(s);
            match r {
                Request::Version => {
                    saw(Seen::Version);
                    Answer {
                        version: Some(self.release.lock().expect("fake lock").unwrap_or("45.0.0.0").into()),
                        ..Answer::of(Outcome::Version)
                    }
                }
                Request::Certificate { .. } => next(&self.certificates).unwrap_or(Answer {
                    // 2099-12-31
                    valid_until: Some(4_102_358_400),
                    ..Answer::of(Outcome::Valid)
                }),
                Request::Validate { datenart, xml } => {
                    if let Err(e) = decuma_eric_worker::plain(&xml) {
                        return Answer::with(Outcome::Setup, "setup", e);
                    }
                    saw(Seen::Validate(DataSet { datenart, xml }));
                    next(&self.verdicts).unwrap_or(Answer::of(Outcome::Valid))
                }
                Request::Preview { datenart, xml } => {
                    if let Err(e) = decuma_eric_worker::plain(&xml) {
                        return Answer::with(Outcome::Setup, "setup", e);
                    }
                    saw(Seen::Preview(DataSet { datenart, xml }));
                    next(&self.verdicts).unwrap_or(Answer {
                        protocol_pdfs: vec![base64::engine::general_purpose::STANDARD.encode(b"%PDF-vorschau")],
                        ..Answer::of(Outcome::Valid)
                    })
                }
                Request::Fetch {
                    mode, idnr, year, name, ..
                } => {
                    if let Err(e) = decuma_eric_worker::vast_request(mode, &idnr, year, &name, &[])
                        .and_then(|x| decuma_eric_worker::sendable(&x, mode, self.mode()))
                    {
                        return Answer::with(Outcome::Setup, "setup", e);
                    }
                    saw(Seen::Fetch(mode, idnr, year));
                    next(&self.fetches).unwrap_or(Answer::of(Outcome::Accepted))
                }
                Request::Send {
                    mode, datenart, xml, ..
                } => {
                    if let Err(e) = decuma_eric_worker::sendable(&xml, mode, self.mode()) {
                        return Answer::with(Outcome::Setup, "setup", e);
                    }
                    let n = {
                        saw(Seen::Send(mode, DataSet { datenart, xml }));
                        self.seen.lock().expect("fake lock").len()
                    };
                    let wait = *self.delay.lock().expect("fake lock");
                    if !wait.is_zero() {
                        tokio::time::sleep(wait).await;
                    }
                    next(&self.answers).unwrap_or(Answer {
                        transferticket: Some(format!("et-fake-{n}")),
                        protocol_pdfs: [&b"%PDF-fake"[..], b"%PDF-zwei"]
                            .map(|p| base64::engine::general_purpose::STANDARD.encode(p))
                            .to_vec(),
                        ..Answer::of(Outcome::Accepted)
                    })
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A worker that is a shell script.
    fn script(name: &str, body: &str) -> (Worker, PrivateDir) {
        let dir = PrivateDir::new().unwrap();
        let p = dir.0.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        (worker(Endpoint::Program(p)), dir)
    }
    fn worker(endpoint: Endpoint) -> Worker {
        Worker {
            endpoint,
            home: "/nowhere".into(),
            id: "12345".into(),
            mode: Mode::Test,
            notice: None,
            journal: None,
            send: tokio::sync::Semaphore::new(2),
            check: tokio::sync::Semaphore::new(2),
            wait: Duration::from_millis(200),
            limit: Duration::from_millis(1500),
            check_limit: Duration::from_millis(1500),
            release: tokio::sync::Mutex::new(None),
        }
    }
    fn send() -> Request {
        Request::Send {
            mode: Mode::Test,
            not_after: u64::MAX,
            datenart: "UStVA_2026".into(),
            xml: "<x/>".into(),
            certificate: "c".into(),
            pin: "p1n-geheim".into(),
        }
    }

    /// A crash, a timeout and an unreadable answer of a sending worker are unknown; of a checking
    /// one they are not. A worker that cannot start sent nothing.
    #[tokio::test]
    async fn a_lost_worker_is_unknown_only_when_it_could_have_sent() {
        for (name, body) in [
            ("crash", "cat >/dev/null; kill -SEGV $$"),
            ("slow", "cat >/dev/null; exec sleep 20"),
            ("garbage", "cat >/dev/null; echo nonsense"),
            ("exit", "cat >/dev/null; echo '{\"outcome\":\"accepted\"}'; exit 3"),
        ] {
            let (w, _dir) = script(name, body);
            assert_eq!(w.call(send()).await.outcome, Outcome::Unknown, "{name}");
            let v = Request::Validate {
                datenart: "ZMDO".into(),
                xml: "<x/>".into(),
            };
            assert_eq!(w.call(v).await.outcome, Outcome::Setup, "{name}");
        }
        let (mut gone, _dir) = script("gone", "true");
        for nowhere in [
            Endpoint::Program("/nowhere/worker".into()),
            Endpoint::Socket("/nowhere/worker".into()),
        ] {
            gone.endpoint = nowhere;
            assert_eq!(gone.call(send()).await.outcome, Outcome::Setup);
        }
    }

    /// An answer never makes the directory of a Mandant, deleted meanwhile.
    #[test]
    fn an_answer_brings_no_directory_back() {
        let d = PrivateDir::new().unwrap();
        let j = Journal::open(d.0.clone()).unwrap();
        assert!(j.add("m", "a.result", &json!({})).is_err() && !d.0.join("m").exists());
        j.write("m", "a.json", &json!({})).unwrap();
        j.add("m", "a.result", &json!({})).unwrap();
    }

    /// Nothing secret in arguments or environment, and the private directory is gone afterwards.
    #[tokio::test]
    async fn the_worker_gets_the_request_on_standard_input_only() {
        let out = PrivateDir::new().unwrap();
        let seen = out.0.join("seen");
        let (w, _dir) = script(
            "spy",
            &format!(
                "(echo args: $*; env; pwd; stat -c %a .) > {0}; touch eric.log; cat >/dev/null; echo '{{\"outcome\":\"valid\"}}'",
                seen.display()
            ),
        );
        assert_eq!(w.call(send()).await.outcome, Outcome::Valid);
        let t = std::fs::read_to_string(&seen).unwrap();
        assert!(
            !t.contains("geheim") && !t.contains("PATH=/home") && !t.contains("12345"),
            "{t}"
        );
        assert!(t.contains("\n700\n"), "{t}");
        let dir = t
            .lines()
            .find(|l| l.contains("/decuma-eric-") && l.starts_with('/'))
            .unwrap();
        assert!(!std::path::Path::new(dir).exists(), "{dir}");
    }

    /// A socket that starts one worker per connection (a service unit of another user): the same
    /// request and answer; a worker that breaks off or never answers is unknown when it could have sent.
    #[tokio::test]
    async fn a_worker_behind_a_socket() {
        for (body, outcome) in [
            ("cat >/dev/null; echo '{\"outcome\":\"rejected\"}'", Outcome::Rejected),
            ("cat >/dev/null; kill -KILL $$", Outcome::Unknown),
            ("cat >/dev/null; exec sleep 5", Outcome::Unknown),
        ] {
            let dir = PrivateDir::new().unwrap();
            let path = dir.0.join("worker.sock");
            let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
            let unit = std::thread::spawn(move || {
                let (s, _) = listener.accept().unwrap();
                let (i, o): (std::os::fd::OwnedFd, std::os::fd::OwnedFd) = (s.try_clone().unwrap().into(), s.into());
                let mut c = std::process::Command::new("/bin/sh")
                    .args(["-c", body])
                    .stdin(i)
                    .stdout(o)
                    .spawn()
                    .unwrap();
                let _ = c.wait();
            });
            let w = worker(Endpoint::Socket(path));
            assert_eq!(w.call(send()).await.outcome, outcome, "{body}");
            unit.join().unwrap();
        }
    }

    /// A library that does not answer is asked once a minute, and who comes meanwhile does not wait.
    #[tokio::test]
    async fn a_release_that_does_not_come_is_not_waited_for() {
        let count = PrivateDir::new().unwrap();
        let n = count.0.join("n");
        let (w, _dir) = script(
            "dead",
            &format!("cat >/dev/null; echo x >> {}; exec sleep 20", n.display()),
        );
        let ask = || w.call(Request::Version);
        let from = std::time::Instant::now();
        let (a, b) = tokio::join!(ask(), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let a = ask().await;
            (a, from.elapsed())
        });
        assert!(a.outcome == Outcome::Setup && b.0.outcome == Outcome::Setup);
        assert!(b.1 < Duration::from_millis(400), "{:?}", b.1);
        assert_eq!(ask().await.outcome, Outcome::Setup);
        assert_eq!(std::fs::read_to_string(&n).unwrap().lines().count(), 1);
    }

    /// No directory is left after a crash, a timeout, or a call that is dropped half way.
    #[tokio::test]
    async fn the_private_directory_never_outlives_the_call() {
        for (body, dropped) in [
            ("kill -SEGV $$", false),
            ("exec sleep 20", false),
            ("exec sleep 20", true),
        ] {
            let out = PrivateDir::new().unwrap();
            let seen = out.0.join("seen");
            let (mut w, _dir) = script(
                "left",
                &format!("pwd > {}; touch eric.log; cat >/dev/null; {body}", seen.display()),
            );
            if dropped {
                w.limit = Duration::from_secs(60);
                let _ = tokio::time::timeout(Duration::from_millis(1000), w.call(send())).await;
            } else {
                assert_eq!(w.call(send()).await.outcome, Outcome::Unknown);
            }
            let dir = std::fs::read_to_string(&seen).unwrap();
            assert!(
                dir.contains("decuma-eric-") && !std::path::Path::new(dir.trim()).exists(),
                "{body}: {dir}"
            );
        }
    }

    /// Checks that hang do not hold up sending; a call without a slot is refused in bounded time; a
    /// release is asked once.
    #[tokio::test]
    async fn slots_are_apart_and_the_wait_is_bounded() {
        let count = PrivateDir::new().unwrap();
        let n = count.0.join("n");
        let (w, _dir) = script(
            "slots",
            &format!(
                "r=$(cat); case $r in *version*) echo x >> {}; echo '{{\"outcome\":\"version\",\"version\":\"45.1\"}}';; *validate*) exec sleep 20;; *) echo '{{\"outcome\":\"rejected\"}}';; esac",
                n.display()
            ),
        );
        for _ in 0..3 {
            assert_eq!(w.call(Request::Version).await.outcome, Outcome::Version);
        }
        assert_eq!(std::fs::read_to_string(&n).unwrap().lines().count(), 1);
        let v = || Request::Validate {
            datenart: "ZMDO".into(),
            xml: "<x/>".into(),
        };
        let (a, b, c, s) = tokio::join!(w.call(v()), w.call(v()), w.call(v()), w.call(send()));
        assert_eq!(s.outcome, Outcome::Rejected);
        assert!([a, b, c].iter().any(|x| x.findings[0].text.contains("busy")));
    }

    #[test]
    fn the_configuration_is_complete_or_refused() {
        let exe = std::env::current_exe().unwrap().display().to_string();
        let vars = |over: &[(&str, &str)]| {
            let mut m: std::collections::HashMap<String, String> =
                [(HOME, "/opt/eric"), (HERSTELLER_ID, "12345"), (WORKER, exe.as_str())]
                    .iter()
                    .chain(over)
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
            m.retain(|_, v| !v.is_empty());
            Worker::from_vars(move |k| m.get(k).cloned())
        };
        assert_eq!(vars(&[]).ok().map(|w| w.mode), Some(Mode::Test), "test is the default");
        let journal = PrivateDir::new().unwrap();
        let j = journal.0.display().to_string();
        let live = vars(&[(MODE, "live"), (JOURNAL, &j)]).unwrap();
        assert!(live.mode == Mode::Live && live.journal().is_some());
        assert!(vars(&[(MODE, "live")]).is_err(), "live needs the journal");
        assert!(matches!(
            vars(&[(WORKER, &format!("unix:{j}"))]).unwrap().endpoint,
            Endpoint::Socket(_)
        ));
        for bad in [
            (HOME, "eric"),
            (HOME, ""),
            (HERSTELLER_ID, ""),
            (HERSTELLER_ID, "00000"),
            // Kennzahl 09 takes exactly the five digits of the Hersteller-ID from 2027, nothing after a
            // star (UStVA-2027.xsd; kb umsatzsteuer/ustva-2027-vordruck.md).
            (HERSTELLER_ID, "123456"),
            (HERSTELLER_ID, "12345*Muster GmbH"),
            (WORKER, "worker"),
            (WORKER, "unix:worker"),
            (WORKER, "unix:/nowhere"),
            (JOURNAL, "journal"),
            (MODE, "ja"),
        ] {
            let e = vars(&[bad]).err().unwrap_or_else(|| panic!("{bad:?}"));
            assert!(bad.0 != HERSTELLER_ID || e.contains("five digits"), "{e}");
        }
    }
}
