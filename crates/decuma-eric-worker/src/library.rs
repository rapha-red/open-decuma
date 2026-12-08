//! The official library, loaded at run time. The functions used are declared here from the public
//! documentation; nothing of the package is compiled in.

use base64::Engine;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use decuma_eric_worker::*;

type Buffer = *mut c_void;

/// EricBearbeiteVorgang's print parameters, version 4.
#[repr(C)]
struct Print {
    version: u32,
    preview: u32,
    duplex: u32,
    file: *const c_char,
    footer: *const c_char,
    callback: Option<extern "C" fn(*const c_char, *const u8, u32, *mut c_void) -> c_int>,
    data: *mut c_void,
}

/// Its signature parameters, version 3.
#[repr(C)]
struct Signature {
    version: u32,
    handle: u32,
    pin: *const c_char,
}

const VALIDIERE: u32 = 1 << 1;
const SENDE: u32 = 1 << 2;
const DRUCKE: u32 = 1 << 5;

/// Every descriptor but the three of the request and the answer; call it before anything is opened.
pub fn close_inherited() -> bool {
    // SAFETY: plain system calls; nothing of this process is open yet.
    unsafe {
        libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) == 0
            // Before Linux 5.9.
            || *libc::__errno_location() == libc::ENOSYS && (3..libc::sysconf(libc::_SC_OPEN_MAX) as i32).all(|fd| {
                libc::close(fd);
                true
            })
    }
}

/// No core dump, no other process of the user reads the memory, no rights gained by what it starts.
pub fn guarded() -> bool {
    // SAFETY: a plain system call.
    not_dumpable() && unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0 }
}

/// Limits before anything is read: no core dump, no other process of the user reads the memory,
/// bounded memory, time and file size. False when the kernel refuses one.
pub fn confine() -> bool {
    let limits = [
        (libc::RLIMIT_CORE, 0),
        (libc::RLIMIT_AS, 4 << 30),
        (libc::RLIMIT_CPU, 120),
        (libc::RLIMIT_FSIZE, 64 << 20),
        (libc::RLIMIT_NOFILE, 512),
    ];
    limits.iter().all(|&(what, max)| {
        let l = libc::rlimit {
            rlim_cur: max,
            rlim_max: max,
        };
        // SAFETY: a plain system call on a local value.
        unsafe { libc::setrlimit(what, &l) == 0 }
    }) && guarded()
        // SAFETY: a plain system call. Without the server nobody reads the answer; what left then is unknown either way.
        && unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0 }
}

/// Whoever waits or no longer waits: after this nothing of this process sends. A thread: started after
/// [`LogDirectory::confine`], which holds for this thread and those it starts.
pub fn end_in_time() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(SECONDS));
        // SAFETY: ends the process at once, whatever the library does.
        unsafe { libc::_exit(5) }
    });
}

/// Whether a directory is ours alone and holds nothing yet.
fn private_and_empty(dir: &std::path::Path) -> bool {
    // SAFETY: no arguments.
    let uid = unsafe { libc::geteuid() };
    std::fs::metadata(dir).is_ok_and(|m| m.is_dir() && m.mode() & 0o077 == 0 && m.uid() == uid)
        && std::fs::read_dir(dir).is_ok_and(|mut e| e.next().is_none())
}

/// Where the library writes its log: the directory the server made, when it is ours; else (a wrapper
/// with another user, a container, a service unit) a new one of mode 0700 in the temporary directory.
/// Emptied, and removed if it is our own, when this goes out of scope.
pub struct LogDirectory {
    path: PathBuf,
    own: bool,
}

impl LogDirectory {
    pub fn open() -> Option<Self> {
        if let Ok(path) = std::env::current_dir()
            && private_and_empty(&path)
        {
            return Some(Self { path, own: false });
        }
        let mut t = std::env::temp_dir()
            .join("decuma-eric-XXXXXX")
            .into_os_string()
            .into_vec();
        t.push(0);
        // SAFETY: a writable, NUL-terminated template.
        if unsafe { libc::mkdtemp(t.as_mut_ptr().cast()) }.is_null() {
            return None;
        }
        t.pop();
        let path = PathBuf::from(std::ffi::OsString::from_vec(t));
        // The library's core or any other file of the process lands there too.
        let own = Self { path, own: true };
        (std::env::set_current_dir(&own.path).is_ok() && private_and_empty(&own.path)).then_some(own)
    }

    /// The library reaches its own files and this directory only ([`crate::landlock`]). A kernel that
    /// cannot: allowed only for a worker its caller trusts less than the service does (`required`).
    pub fn confine(&self, required: bool) -> bool {
        let Some(home) = std::env::var_os(HOME).map(PathBuf::from).filter(|h| h.is_absolute()) else {
            // Nothing is loaded without it; the answer says so.
            return true;
        };
        // The library puts its temporary files where it may.
        // SAFETY: no other thread yet.
        let tmp = std::env::temp_dir();
        unsafe { std::env::set_var("TMPDIR", &self.path) };
        let confined =
            crate::landlock::restrict(&home, &self.path, &tmp) || (!required && crate::landlock::version() == 0);
        confined && (crate::seccomp::restrict() || !required)
    }
}

impl Drop for LogDirectory {
    fn drop(&mut self) {
        if self.own {
            let _ = std::fs::remove_dir_all(&self.path);
            return;
        }
        for e in std::fs::read_dir(&self.path).into_iter().flatten().flatten() {
            let _ = match e.file_type() {
                Ok(t) if t.is_dir() => std::fs::remove_dir_all(e.path()),
                _ => std::fs::remove_file(e.path()),
            };
        }
    }
}

struct Library {
    handle: *mut c_void,
    id: String,
}

macro_rules! call {
    ($lib:expr, $name:literal, fn($($t:ty),*) -> $r:ty, $($a:expr),*) => {{
        let f: unsafe extern "C" fn($($t),*) -> $r = std::mem::transmute($lib.symbol(concat!($name, "\0"))?);
        f($($a),*)
    }};
}

impl Library {
    fn symbol(&self, name: &str) -> Result<*mut c_void, String> {
        // SAFETY: `name` ends with a NUL (macro `call`), the handle is open.
        let p = unsafe { libc::dlsym(self.handle, name.as_ptr().cast()) };
        if p.is_null() {
            return Err(format!("the library has no {}", name.trim_end_matches('\0')));
        }
        Ok(p)
    }

    fn open(id: &str, log: &std::path::Path) -> Result<Self, String> {
        let home = PathBuf::from(std::env::var(HOME).map_err(|_| format!("{HOME} is not set"))?);
        if !home.is_absolute() {
            return Err(format!("{HOME} is not an absolute path"));
        }
        if !id_ok(id) {
            return Err(format!("{HERSTELLER_ID} is not five digits"));
        }
        let lib = home.join("lib");
        let path = cstring(lib.join("libericapi.so").to_string_lossy().as_bytes())?;
        // SAFETY: the operator's own library, the path is absolute and NUL-terminated.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW) };
        if handle.is_null() {
            return Err(format!("libericapi.so of {HOME} does not load"));
        }
        let l = Library { handle, id: id.into() };
        let (p, log) = (
            cstring(lib.to_string_lossy().as_bytes())?,
            cstring(log.to_string_lossy().as_bytes())?,
        );
        // SAFETY: signatures as documented; the strings outlive the call.
        let rc = unsafe {
            call!(
                l,
                "EricInitialisiere",
                fn(*const c_char, *const c_char) -> c_int,
                p.as_ptr(),
                log.as_ptr()
            )
        };
        if rc != RC_OK {
            return Err(format!("the library does not start ({rc})"));
        }
        Ok(l)
    }

    fn close(&self) {
        let _ = || -> Result<c_int, String> {
            // SAFETY: no arguments.
            Ok(unsafe { call!(self, "EricBeende", fn() -> c_int,) })
        }();
    }

    /// A call with two fresh return buffers: its code and their texts, without the sender's number.
    fn buffered(
        &self,
        f: impl FnOnce(Buffer, Buffer) -> Result<c_int, String>,
    ) -> Result<(c_int, String, String), String> {
        self.buffered_as(true, f)
    }

    /// As [`Self::buffered`]; `mask` false keeps the texts as they are: data from the server (a
    /// Datenpaket, a decoded Beleg), where a figure equal to the sender's number is the data.
    fn buffered_as(
        &self,
        mask: bool,
        f: impl FnOnce(Buffer, Buffer) -> Result<c_int, String>,
    ) -> Result<(c_int, String, String), String> {
        // SAFETY: buffers are made, read and freed by the library that owns them.
        unsafe {
            let a = call!(self, "EricRueckgabepufferErzeugen", fn() -> Buffer,);
            let b = call!(self, "EricRueckgabepufferErzeugen", fn() -> Buffer,);
            if a.is_null() || b.is_null() {
                return Err("no return buffer".into());
            }
            let rc = f(a, b)?;
            let mut read = [String::new(), String::new()];
            for (t, p) in read.iter_mut().zip([a, b]) {
                let c = call!(self, "EricRueckgabepufferInhalt", fn(Buffer) -> *const c_char, p);
                if !c.is_null() {
                    let s = CStr::from_ptr(c).to_string_lossy();
                    *t = if mask { masked(&s, &self.id) } else { s.into_owned() };
                }
                call!(self, "EricRueckgabepufferFreigeben", fn(Buffer) -> c_int, p);
            }
            let [x, y] = read;
            Ok((rc, x, y))
        }
    }

    fn version(&self) -> Result<String, String> {
        // SAFETY: as documented.
        let (_, x, _) = self.buffered(|a, _| Ok(unsafe { call!(self, "EricVersion", fn(Buffer) -> c_int, a) }))?;
        blocks(&x, "Bibliothek")
            .into_iter()
            .find(|b| texts(b, "Name").iter().any(|n| n == "libericapi.so"))
            .and_then(|b| texts(b, "Produktversion").into_iter().next())
            .map(|v| v.replace(", ", "."))
            .ok_or_else(|| "the library names no version".into())
    }

    fn error_text(&self, rc: c_int) -> String {
        // SAFETY: as documented.
        self.buffered(|a, _| Ok(unsafe { call!(self, "EricHoleFehlerText", fn(c_int, Buffer) -> c_int, rc, a) }))
            .map(|(_, t, _)| t)
            .unwrap_or_default()
    }

    fn process(
        &self,
        xml: &CStr,
        datenart: &CStr,
        flags: u32,
        print: *const Print,
        signature: *const Signature,
    ) -> Result<(c_int, String, String), String> {
        self.process_as(true, xml, datenart, flags, print, signature)
    }

    fn process_as(
        &self,
        mask: bool,
        xml: &CStr,
        datenart: &CStr,
        flags: u32,
        print: *const Print,
        signature: *const Signature,
    ) -> Result<(c_int, String, String), String> {
        // SAFETY: as documented; every pointer outlives the call.
        self.buffered_as(mask, |a, b| {
            Ok(unsafe {
                call!(
                    self,
                    "EricBearbeiteVorgang",
                    fn(*const c_char, *const c_char, u32, *const Print, *const Signature, Buffer, Buffer) -> c_int,
                    xml.as_ptr(),
                    datenart.as_ptr(),
                    flags,
                    print,
                    signature,
                    a,
                    b
                )
            })
        })
    }

    fn validate(&self, xml: &CStr, datenart: &CStr) -> Result<Answer, String> {
        let (rc, x, _) = self.process(xml, datenart, VALIDIERE, std::ptr::null(), std::ptr::null())?;
        Ok(match rc {
            RC_OK => Answer::of(Outcome::Valid),
            RC_PLAUSIBILITY => {
                let found = findings(&x);
                if found.is_empty() {
                    Answer::with(Outcome::Invalid, rc.to_string(), self.error_text(rc))
                } else {
                    Answer {
                        findings: found,
                        ..Answer::of(Outcome::Invalid)
                    }
                }
            }
            rc => Answer::with(Outcome::Invalid, rc.to_string(), self.error_text(rc)),
        })
    }

    /// The print preview (EBV-9, `vorschau` = 1): the PDF only when the check finds no error; one that
    /// shows our Hersteller-ID more often than the data set holds it is withheld.
    fn preview(&self, xml: &CStr, datenart: &CStr, allowed: usize) -> Result<Answer, String> {
        let mut pdfs: Vec<Vec<u8>> = Vec::new();
        let print = Print {
            version: 4,
            preview: 1,
            duplex: 0,
            file: std::ptr::null(),
            footer: std::ptr::null(),
            callback: Some(take_pdf),
            data: (&raw mut pdfs).cast(),
        };
        let (rc, x, _) = self.process(xml, datenart, VALIDIERE | DRUCKE, &print, std::ptr::null())?;
        if rc != RC_OK {
            let found = findings(&x);
            return Ok(if found.is_empty() {
                Answer::with(Outcome::Invalid, rc.to_string(), self.error_text(rc))
            } else {
                Answer {
                    findings: found,
                    ..Answer::of(Outcome::Invalid)
                }
            });
        }
        let (kept, withheld) = kept_protocols(pdfs, &self.id, allowed);
        let mut a = Answer::of(Outcome::Valid);
        a.protocol_pdfs = kept;
        if withheld > 0 {
            a.findings.push(Finding {
                code: "protocol_withheld".into(),
                text: "Die Vorschau wird nicht gezeigt, weil sie eine Kennung der Software enthält.".into(),
            });
        }
        Ok(a)
    }

    /// A handle to the certificate, or the library's code.
    fn open_certificate(&self, certificate: &[u8], pin: &CStr) -> Result<Result<u32, c_int>, String> {
        let mut handle = 0u32;
        // SAFETY: as documented; the bytes outlive the call.
        let rc = unsafe {
            call!(
                self,
                "EricZertifikatOeffnenAusBytes",
                fn(*mut u32, *const u8, u32, *const c_char) -> c_int,
                &mut handle,
                certificate.as_ptr(),
                certificate.len() as u32,
                pin.as_ptr()
            )
        };
        Ok(if rc == RC_OK { Ok(handle) } else { Err(rc) })
    }

    fn close_certificate(&self, handle: u32) {
        // SAFETY: a handle opened above.
        let _ = || -> Result<c_int, String> {
            Ok(unsafe { call!(self, "EricCloseHandleToCertificate", fn(u32) -> c_int, handle) })
        }();
    }

    /// Until when the certificate is valid, read by the library from the open certificate.
    fn properties(&self, handle: u32, pin: &CStr) -> Result<Answer, String> {
        // SAFETY: as documented.
        let (rc, x, _) = self.buffered(|a, _| {
            Ok(unsafe {
                call!(
                    self,
                    "EricHoleZertifikatEigenschaften",
                    fn(u32, *const c_char, Buffer) -> c_int,
                    handle,
                    pin.as_ptr(),
                    a
                )
            })
        })?;
        Ok(match (rc, valid_until(&x)) {
            (RC_OK, Some(end)) => Answer {
                valid_until: Some(end),
                ..Answer::of(Outcome::Valid)
            },
            (RC_OK, None) => Answer::with(
                Outcome::Invalid,
                "validity",
                "the certificate names no end of its validity",
            ),
            (rc, _) => Answer::with(Outcome::Invalid, rc.to_string(), self.error_text(rc)),
        })
    }

    fn certificate(&self, certificate: &[u8], pin: &CStr) -> Result<Answer, String> {
        match self.open_certificate(certificate, pin)? {
            Err(rc) => Ok(Answer::with(Outcome::Invalid, rc.to_string(), self.error_text(rc))),
            Ok(handle) => {
                let a = self.properties(handle, pin);
                self.close_certificate(handle);
                a
            }
        }
    }

    /// The open certificate, valid now, in time; else the answer why nothing was sent.
    fn usable_certificate(
        &self,
        certificate: &[u8],
        pin: &CStr,
        not_after: u64,
    ) -> Result<Result<u32, Answer>, String> {
        let handle = match self.open_certificate(certificate, pin)? {
            Ok(h) => h,
            Err(rc) => {
                return Ok(Err(Answer::with(
                    Outcome::Rejected,
                    rc.to_string(),
                    self.error_text(rc),
                )));
            }
        };
        let p = self.properties(handle, pin)?;
        let refused = match p.valid_until {
            None => Some(p),
            Some(end) if end < unix_now() as i64 => Some(Answer::with(
                Outcome::Rejected,
                "expired",
                "the certificate has expired",
            )),
            Some(_) if unix_now() > not_after => Some(Answer::with(
                Outcome::Rejected,
                "late",
                "the worker started too late; nothing was sent",
            )),
            Some(_) => None,
        };
        Ok(match refused {
            Some(a) => {
                self.close_certificate(handle);
                Err(Answer {
                    outcome: Outcome::Rejected,
                    ..a
                })
            }
            None => Ok(handle),
        })
    }

    /// The Belegabruf (ERiC-Entwicklerhandbuch 45.2.6.0, 9.2.4.2): the Anfrage for the list, the
    /// Abholung of every listed Beleg, each Datenpaket decoded with the same certificate. No
    /// confirmation: "Die Abholung von VaSt-Belegen braucht nicht bestätigt zu werden".
    #[allow(clippy::too_many_arguments)]
    fn fetch(
        &self,
        mode: Mode,
        idnr: &str,
        year: i32,
        name: &str,
        certificate: &[u8],
        pin: &CStr,
        not_after: u64,
    ) -> Result<Answer, String> {
        let handle = match self.usable_certificate(certificate, pin, not_after)? {
            Ok(h) => h,
            Err(a) => return Ok(a),
        };
        let a = self.fetch_with(handle, mode, idnr, year, name, pin);
        self.close_certificate(handle);
        a
    }

    fn fetch_with(
        &self,
        handle: u32,
        mode: Mode,
        idnr: &str,
        year: i32,
        name: &str,
        pin: &CStr,
    ) -> Result<Answer, String> {
        let signature = Signature {
            version: 3,
            handle,
            pin: pin.as_ptr(),
        };
        let datenart = cstring(VAST)?;
        let round = |ids: &[String]| -> Result<Result<String, Answer>, String> {
            let xml = vast_request(mode, idnr, year, name, ids)?;
            let switch = Mode::from_switch(std::env::var(MODE).ok().as_deref())?;
            sendable(&xml, mode, switch)?;
            let (rc, _, server) = self.process_as(
                false,
                &cstring(with_id(&xml, &self.id))?,
                &datenart,
                VALIDIERE | SENDE,
                std::ptr::null(),
                &signature,
            )?;
            let errors = vast_errors(&server);
            Ok(match (rc, errors.is_empty()) {
                (RC_OK, true) => Ok(server),
                (_, false) => Err(Answer {
                    findings: errors,
                    ..Answer::of(Outcome::Rejected)
                }),
                (rc, true) => Err(Answer::with(Outcome::Rejected, rc.to_string(), self.error_text(rc))),
            })
        };
        let list = match round(&[])? {
            Ok(s) => s,
            Err(a) => return Ok(a),
        };
        let mut documents = vec![];
        for ids in attributes(&list, "Id", "id").chunks(VAST_BLOCKS) {
            let fetched = match round(ids)? {
                Ok(s) => s,
                Err(a) => return Ok(a),
            };
            for p in datenpakete(&fetched) {
                let p = cstring(p)?;
                // SAFETY: as documented; the handle is open, the strings outlive the call.
                let (rc, doc, _) = self.buffered_as(false, |a, _| {
                    Ok(unsafe {
                        call!(
                            self,
                            "EricDekodiereDaten",
                            fn(u32, *const c_char, *const c_char, Buffer) -> c_int,
                            handle,
                            pin.as_ptr(),
                            p.as_ptr(),
                            a
                        )
                    })
                })?;
                if rc != RC_OK {
                    return Ok(Answer::with(Outcome::Rejected, rc.to_string(), self.error_text(rc)));
                }
                documents.push(doc);
            }
        }
        Ok(Answer {
            documents,
            ..Answer::of(Outcome::Accepted)
        })
    }

    fn send(
        &self,
        xml: &CStr,
        datenart: &CStr,
        certificate: &[u8],
        pin: &CStr,
        not_after: u64,
        allowed: usize,
    ) -> Result<Answer, String> {
        // Without the network first: whatever this refuses has not left.
        let v = self.validate(xml, datenart)?;
        if v.outcome != Outcome::Valid {
            return Ok(Answer {
                outcome: Outcome::Rejected,
                ..v
            });
        }
        let handle = match self.usable_certificate(certificate, pin, not_after)? {
            Ok(h) => h,
            Err(a) => return Ok(a),
        };
        let mut pdfs: Vec<Vec<u8>> = Vec::new();
        let print = Print {
            version: 4,
            preview: 0,
            duplex: 0,
            file: std::ptr::null(),
            footer: std::ptr::null(),
            callback: Some(take_pdf),
            data: (&raw mut pdfs).cast(),
        };
        let signature = Signature {
            version: 3,
            handle,
            pin: pin.as_ptr(),
        };
        // From here on an error may mean that it left.
        let sent = self.process(xml, datenart, VALIDIERE | SENDE | DRUCKE, &print, &signature);
        self.close_certificate(handle);
        let mut a = match sent {
            Ok((rc, x, server)) => classify(rc, &self.error_text(rc), &x, &server),
            Err(e) => Answer::with(Outcome::Unknown, "library", e),
        };
        let (kept, withheld) = kept_protocols(pdfs, &self.id, allowed);
        a.protocol_pdfs = kept;
        if withheld > 0 {
            let ticket = a.transferticket.as_deref().unwrap_or("-");
            a.findings.push(Finding {
                code: "protocol_withheld".into(),
                text: format!(
                    "Das Protokoll der Übermittlung wird nicht gespeichert, weil es eine Kennung der Software enthält. Nachweis der Übermittlung ist das Transferticket {ticket}."
                ),
            });
        }
        Ok(a)
    }
}

extern "C" fn take_pdf(_: *const c_char, data: *const u8, n: u32, to: *mut c_void) -> c_int {
    if data.is_null() || to.is_null() {
        return 1;
    }
    // SAFETY: `to` is the Vec of `send` or `preview`, alive during the call; `data` holds `n` bytes.
    unsafe { (*to.cast::<Vec<Vec<u8>>>()).push(std::slice::from_raw_parts(data, n as usize).to_vec()) };
    0
}

fn cstring(b: impl Into<Vec<u8>>) -> Result<CString, String> {
    CString::new(b).map_err(|_| "a NUL in the request".into())
}

fn setup(text: impl Into<String>) -> Answer {
    Answer::with(Outcome::Setup, "setup", text)
}

/// Checks the request, then runs it; the checks need no library.
pub fn run(c: Call, log: &LogDirectory) -> Answer {
    let checked = match &c.request {
        Request::Version | Request::Certificate { .. } => Ok(()),
        Request::Validate { datenart, xml } | Request::Preview { datenart, xml } => {
            plain(xml).and(datenart_ok(datenart).then_some(()).ok_or("the Datenart is no name"))
        }
        Request::Send {
            mode, datenart, xml, ..
        } => Mode::from_switch(std::env::var(MODE).ok().as_deref())
            .map_err(|_| "the switch of the installation is not readable")
            .and_then(|switch| sendable(xml, *mode, switch))
            .and(datenart_ok(datenart).then_some(()).ok_or("the Datenart is no name")),
        Request::Fetch {
            mode, idnr, year, name, ..
        } => Mode::from_switch(std::env::var(MODE).ok().as_deref())
            .map_err(|_| "the switch of the installation is not readable")
            .and_then(|switch| vast_request(*mode, idnr, *year, name, &[]).and_then(|x| sendable(&x, *mode, switch))),
    };
    if let Err(e) = checked {
        return setup(e);
    }
    let l = match Library::open(&c.hersteller_id, &log.path) {
        Ok(l) => l,
        Err(e) => return setup(e),
    };
    let answer = execute(&l, c.request).unwrap_or_else(setup);
    l.close();
    answer
}

fn opened(certificate: &str) -> Result<Vec<u8>, String> {
    base64::engine::general_purpose::STANDARD
        .decode(certificate)
        .map_err(|_| "the certificate is no base64".into())
}

fn execute(l: &Library, r: Request) -> Result<Answer, String> {
    match r {
        Request::Version => Ok(Answer {
            version: Some(l.version()?),
            ..Answer::of(Outcome::Version)
        }),
        Request::Validate { datenart, xml } => l.validate(&cstring(with_id(&xml, &l.id))?, &cstring(datenart)?),
        Request::Preview { datenart, xml } => l.preview(
            &cstring(with_id(&xml, &l.id))?,
            &cstring(datenart)?,
            allowed_count(&xml, &l.id),
        ),
        Request::Certificate { certificate, pin } => l.certificate(&opened(&certificate)?, &cstring(pin)?),
        Request::Send {
            datenart,
            xml,
            certificate,
            pin,
            not_after,
            ..
        } => l.send(
            &cstring(with_id(&xml, &l.id))?,
            &cstring(datenart)?,
            &opened(&certificate)?,
            &cstring(pin)?,
            not_after,
            allowed_count(&xml, &l.id),
        ),
        Request::Fetch {
            mode,
            not_after,
            idnr,
            year,
            name,
            certificate,
            pin,
        } => l.fetch(
            mode,
            &idnr,
            year,
            &name,
            &opened(&certificate)?,
            &cstring(pin)?,
            not_after,
        ),
    }
}
