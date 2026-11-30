//! The official library, loaded at run time. The functions used are declared here from the public
//! documentation; nothing of the package is compiled in.

use base64::Engine;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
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
    }) && not_dumpable()
        // SAFETY: plain system calls.
        && unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0 }
        // Without the server nobody reads the answer; what left then is unknown either way.
        && unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0 }
}

/// The library's log is written here only: our own directory nobody else can read.
fn private_directory() -> Result<PathBuf, &'static str> {
    let dir = std::env::current_dir().map_err(|_| "no working directory")?;
    let m = std::fs::metadata(&dir).map_err(|_| "no working directory")?;
    // SAFETY: no arguments.
    if m.mode() & 0o077 != 0 || m.uid() != unsafe { libc::geteuid() } {
        return Err("the working directory is not private (mode 0700, own user)");
    }
    Ok(dir)
}

/// Removes what the library wrote; the caller removes the directory itself. Only below a directory
/// that was private and empty when the worker started.
pub fn clear_directory() {
    let Ok(dir) = private_directory() else { return };
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let _ = match e.file_type() {
            Ok(t) if t.is_dir() => std::fs::remove_dir_all(e.path()),
            _ => std::fs::remove_file(e.path()),
        };
    }
}

/// Whether the working directory is ours alone and holds nothing yet.
pub fn empty_directory() -> bool {
    private_directory().is_ok_and(|d| std::fs::read_dir(d).is_ok_and(|mut e| e.next().is_none()))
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

    fn open() -> Result<Self, String> {
        let home = PathBuf::from(std::env::var(HOME).map_err(|_| format!("{HOME} is not set"))?);
        if !home.is_absolute() {
            return Err(format!("{HOME} is not an absolute path"));
        }
        let id = std::env::var(HERSTELLER_ID).unwrap_or_default().trim().to_string();
        if !id_ok(&id) {
            return Err(format!("{HERSTELLER_ID} is not five digits"));
        }
        let log = private_directory()?;
        let lib = home.join("lib");
        let path = cstring(lib.join("libericapi.so").to_string_lossy().as_bytes())?;
        // SAFETY: the operator's own library, the path is absolute and NUL-terminated.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW) };
        if handle.is_null() {
            return Err(format!("libericapi.so of {HOME} does not load"));
        }
        let l = Library { handle, id };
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
                    *t = without_id(&CStr::from_ptr(c).to_string_lossy(), &self.id);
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
        // SAFETY: as documented; every pointer outlives the call.
        self.buffered(|a, b| {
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

    fn send(&self, xml: &CStr, datenart: &CStr, certificate: &[u8], pin: &CStr) -> Result<Answer, String> {
        // Without the network first: whatever this refuses has not left.
        let v = self.validate(xml, datenart)?;
        if v.outcome != Outcome::Valid {
            return Ok(Answer {
                outcome: Outcome::Rejected,
                ..v
            });
        }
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
        if rc != RC_OK {
            return Ok(Answer::with(Outcome::Rejected, rc.to_string(), self.error_text(rc)));
        }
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
        // SAFETY: the handle opened above.
        let _ = || -> Result<c_int, String> {
            Ok(unsafe { call!(self, "EricCloseHandleToCertificate", fn(u32) -> c_int, handle) })
        }();
        let mut a = match sent {
            Ok((rc, x, server)) => classify(rc, &self.error_text(rc), &x, &server),
            Err(e) => Answer::with(Outcome::Unknown, "library", e),
        };
        a.protocol_pdfs = pdfs
            .iter()
            .map(|p| base64::engine::general_purpose::STANDARD.encode(p))
            .collect();
        Ok(a)
    }
}

extern "C" fn take_pdf(_: *const c_char, data: *const u8, n: u32, to: *mut c_void) -> c_int {
    if data.is_null() || to.is_null() {
        return 1;
    }
    // SAFETY: `to` is the Vec of `send`, alive during the call; `data` holds `n` bytes.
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
pub fn run(r: Request) -> Answer {
    if !empty_directory() {
        return setup("the working directory is not private and empty");
    }
    let checked = match &r {
        Request::Version => Ok(()),
        Request::Validate { datenart, xml } => {
            plain(xml).and(datenart_ok(datenart).then_some(()).ok_or("the Datenart is no name"))
        }
        Request::Send {
            mode, datenart, xml, ..
        } => Mode::from_switch(std::env::var(MODE).ok().as_deref())
            .map_err(|_| "the switch of the installation is not readable")
            .and_then(|switch| sendable(xml, *mode, switch))
            .and(datenart_ok(datenart).then_some(()).ok_or("the Datenart is no name")),
    };
    if let Err(e) = checked {
        return setup(e);
    }
    let l = match Library::open() {
        Ok(l) => l,
        Err(e) => return setup(e),
    };
    let answer = execute(&l, r).unwrap_or_else(setup);
    l.close();
    answer
}

fn execute(l: &Library, r: Request) -> Result<Answer, String> {
    match r {
        Request::Version => Ok(Answer {
            version: Some(l.version()?),
            ..Answer::of(Outcome::Version)
        }),
        Request::Validate { datenart, xml } => l.validate(&cstring(with_id(&xml, &l.id))?, &cstring(datenart)?),
        Request::Send {
            datenart,
            xml,
            certificate,
            pin,
            ..
        } => {
            let certificate = base64::engine::general_purpose::STANDARD
                .decode(certificate)
                .map_err(|_| "the certificate is no base64")?;
            l.send(
                &cstring(with_id(&xml, &l.id))?,
                &cstring(datenart)?,
                &certificate,
                &cstring(pin)?,
            )
        }
    }
}
