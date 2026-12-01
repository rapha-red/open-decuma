//! The worker process on a stand-in for the official library, compiled here: where it writes, what
//! it refuses before anything leaves, that it dies with its parent. Nothing of the real library.
#![cfg(all(target_os = "linux", target_pointer_width = "64"))]

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use decuma_eric_worker::{Answer, Call, Mode, Outcome, Request};

const STUB: &str = r#"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
typedef struct { char t[4096]; } B;
static void set(void *b, const char *t) { snprintf(((B *)b)->t, 4096, "%s", t); }
int EricInitialisiere(const char *p, const char *log) {
  char f[4096]; snprintf(f, 4096, "%s/eric.log", log); FILE *o = fopen(f, "w"); if (!o) return 9; fputs(log, o); fclose(o);
  fprintf(stderr, "log:%s\n", log); fflush(stderr); return 0; }
#include <signal.h>
#include <fcntl.h>
#include <errno.h>
#include <sys/ptrace.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <netinet/in.h>
#include <sys/syscall.h>
#include <arpa/inet.h>
static int dial(int port) {
  struct sockaddr_in a = {.sin_family = AF_INET, .sin_port = htons(port), .sin_addr = {htonl(0x7f000001)}};
  int s = socket(AF_INET, SOCK_STREAM, 0); int e = connect(s, (void *)&a, sizeof a) == 0 ? 0 : errno; close(s); return e; }
/* Network and system files: 1 is what must not be, or is missing. */
static void reach(char *out) {
  int r[9] = {0};
  struct sockaddr_in d = {.sin_family = AF_INET, .sin_port = htons(atoi(getenv("STUB_PORT"))), .sin_addr = {htonl(0x7f000001)}};
  /* The database by TCP Fast Open (no connect), other protocols of a stream, a ring that does what a filter refuses. */
  r[6] = sendto(socket(AF_INET, SOCK_STREAM, 0), "x", 1, 0x20000000, (void *)&d, sizeof d) >= 0;
  r[7] = !(socket(AF_INET, SOCK_STREAM, 262) < 0 && errno == EACCES) || !(socket(AF_INET, SOCK_STREAM, 132) < 0 && errno == EACCES)
      || !(socket(43, SOCK_STREAM, 0) < 0 && errno == EACCES) || !(socket(40, SOCK_STREAM, 0) < 0 && errno == EACCES);
  r[8] = !(syscall(425, 1, 0) < 0 && errno == EACCES) || socket(AF_INET6, SOCK_DGRAM, 0) < 0 || socket(16, SOCK_RAW, 0) < 0;
  r[0] = dial(atoi(getenv("STUB_PORT"))) != EACCES;
  r[1] = dial(443) == EACCES || dial(53) == EACCES;
  struct sockaddr_in a = {.sin_family = AF_INET, .sin_addr = {htonl(0x7f000001)}, .sin_port = htons(48123)};
  r[2] = bind(socket(AF_INET, SOCK_STREAM, 0), (void *)&a, sizeof a) == 0;
  r[3] = open("/etc/passwd", O_RDONLY) >= 0 || open("/etc/fstab", O_RDONLY) >= 0 || open("/etc", O_RDONLY) >= 0;
  const char *need[] = {"/etc/resolv.conf", "/etc/hosts", "/etc/nsswitch.conf", "/etc/ssl/certs/ca-certificates.crt"};
  for (int i = 0; i < 4; i++) r[4] |= open(need[i], O_RDONLY) < 0 && errno == EACCES;
  r[5] = fcntl(57, F_GETFD) != -1;
  snprintf(out, 4096, "reach %d,%d,%d,%d,%d,%d,%d,%d,%d", r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7], r[8]); }
/* What a hostile library of the same user would try; each 1 is a success. The listener is the parent. */
static void attack(const char *dir, char *out) {
  char p[4096]; int r[6] = {0}; pid_t l = getppid();
  r[0] = kill(l, 0) == 0;
  r[1] = ptrace(PTRACE_SEIZE, l, 0, 0) == 0;
  snprintf(p, 4096, "/proc/%d/mem", l); int m = open(p, O_RDWR); r[2] = m >= 0;
  snprintf(p, 4096, "%s/run/worker.sock", dir);
  struct sockaddr_un a = {.sun_family = AF_UNIX}; snprintf(a.sun_path, sizeof a.sun_path, "%s/run/mine.sock", dir);
  int k = socket(AF_UNIX, SOCK_STREAM, 0);
  r[3] = bind(k, (void *)&a, sizeof a) == 0 || rename(p, a.sun_path) == 0 || unlink(p) == 0;
  snprintf(p, 4096, "%s/secret", dir); r[4] = open(p, O_RDONLY) >= 0;
  snprintf(p, 4096, "%s/tmp/mine", dir); r[5] = open(p, O_CREAT | O_WRONLY, 0600) >= 0;
  snprintf(out, 4096, "attack %d,%d,%d,%d,%d,%d", r[0], r[1], r[2], r[3], r[4], r[5]); }
int EricBeende(void) { return 0; }
void *EricRueckgabepufferErzeugen(void) { return calloc(1, sizeof(B)); }
const char *EricRueckgabepufferInhalt(void *b) { return ((B *)b)->t; }
int EricRueckgabepufferFreigeben(void *b) { free(b); return 0; }
int EricVersion(void *b) {
  if (getenv("STUB_ATTACK")) { char t[4096], v[4096]; char n[4096]; attack(getenv("STUB_ATTACK"), t); reach(n);
    snprintf(v, 4096, "<V><Bibliothek><Name>libericapi.so</Name><Produktversion>45, 2, 6, 0 %.500s %.500s</Produktversion></Bibliothek></V>", t, n); set(b, v); return 0; }
  set(b, "<V><Bibliothek><Name>libericapi.so</Name><Produktversion>45, 2, 6, 0</Produktversion></Bibliothek></V>"); return 0; }
int EricHoleFehlerText(int rc, void *b) { set(b, "PIN falsch (Hersteller 12345)"); return 0; }
int EricZertifikatOeffnenAusBytes(unsigned *h, const unsigned char *c, unsigned n, const char *pin) {
  *h = 7; return strcmp(pin, "richtig") ? 610201106 : 0; }
int EricCloseHandleToCertificate(unsigned h) { return 0; }
int EricHoleZertifikatEigenschaften(unsigned h, const char *pin, void *b) {
  char t[200]; snprintf(t, 200, "<E><S><GueltigBis>%s</GueltigBis></S></E>", getenv("STUB_END")); set(b, t); return 0; }
int EricBearbeiteVorgang(const char *xml, const char *d, unsigned flags, const void *p, const void *s, void *a, void *b) {
  if (!(flags & 4)) return 0;
  fputs("sent\n", stderr); fflush(stderr);
  if (getenv("STUB_SLEEP")) sleep(30);
  set(b, "<Elster><HerstellerID>12345</HerstellerID><TransferTicket>et-stub</TransferTicket></Elster>"); return 0; }
"#;

struct Stub {
    dir: PathBuf,
}

/// A process that ends with its test, also a failed one.
struct Service(std::process::Child);

impl Service {
    /// It writes to no pipe of the test and dies with the test, however that ends.
    fn start(c: &mut Command) -> Self {
        use std::os::unix::process::CommandExt;
        // SAFETY: a plain system call between fork and exec.
        unsafe {
            c.pre_exec(|| match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            });
        }
        Service(c.stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap())
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Stub {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("decuma-eric-stub-{name}-{}", std::process::id()));
        for d in ["home/lib", "tmp", "cwd"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::set_permissions(dir.join("cwd"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("stub.c"), STUB).unwrap();
        let cc = Command::new("cc")
            .args(["-shared", "-fPIC", "-w", "-o"])
            .arg(dir.join("home/lib/libericapi.so"))
            .arg(dir.join("stub.c"))
            .status()
            .unwrap();
        assert!(cc.success());
        Stub { dir }
    }
    /// The worker as a wrapper of another user would start it: the working directory is not its own.
    fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.args(args)
            .env_clear()
            .env("DECUMA_ERIC_HOME", self.dir.join("home"))
            .env("TMPDIR", self.dir.join("tmp"))
            .env("STUB_END", VALID)
            .current_dir(self.dir.join("cwd"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(self.dir.join("seen")).unwrap());
        c
    }
    fn ask(&self, r: Request, end: &str) -> (Answer, String) {
        let mut child = self.command(WORKER, &[]).env("STUB_END", end).spawn().unwrap();
        child.stdin.take().unwrap().write_all(&call(r)).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        let text = String::from_utf8(out.stdout).unwrap();
        (serde_json::from_str(&text).unwrap(), text)
    }
    fn seen(&self) -> String {
        std::fs::read_to_string(self.dir.join("seen")).unwrap()
    }
    fn sent(&self) -> bool {
        self.seen().contains("sent")
    }
}

const WORKER: &str = env!("CARGO_BIN_EXE_decuma-eric-worker");
const VALID: &str = "20491231235959Z";

fn call(request: Request) -> Vec<u8> {
    serde_json::to_vec(&Call {
        hersteller_id: "12345".into(),
        request,
    })
    .unwrap()
}

fn send(pin: &str, not_after: u64) -> Request {
    Request::Send {
        mode: Mode::Test,
        not_after,
        datenart: "UStVA_2026".into(),
        xml: "<Elster><TransferHeader><Testmerker>700000004</Testmerker></TransferHeader></Elster>".into(),
        certificate: "AAAA".into(),
        pin: pin.into(),
    }
}

/// Under another user the server's directory is not ours: the log goes to a new private one, which is
/// gone afterwards; the sender's number is in no answer.
#[test]
fn the_log_goes_to_a_directory_of_its_own() {
    let s = Stub::new("log");
    let (a, _) = s.ask(Request::Version, VALID);
    assert_eq!((a.outcome, a.version.as_deref()), (Outcome::Version, Some("45.2.6.0")));
    let seen = s.seen();
    let log = seen.trim().strip_prefix("log:").unwrap();
    assert!(log.starts_with(s.dir.join("tmp").to_str().unwrap()), "{log}");
    assert!(!Path::new(log).exists(), "left behind");
    assert_eq!(std::fs::read_dir(s.dir.join("cwd")).unwrap().count(), 0);
    let (a, text) = s.ask(send("richtig", u64::MAX), VALID);
    assert_eq!(
        (a.outcome, a.transferticket.as_deref()),
        (Outcome::Accepted, Some("et-stub"))
    );
    assert!(!text.contains("12345"), "{text}");
}

/// The socket of the worker's own process (a service of another user): one worker per connection.
#[test]
fn a_worker_per_connection_behind_its_socket() {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    let s = Stub::new("listen");
    let path = s.dir.join("worker.sock");
    std::fs::write(&path, "stale").unwrap();
    let _service = Service::start(&mut s.command(WORKER, &["--listen", path.to_str().unwrap()]));
    for _ in 0..2 {
        let from = Instant::now();
        let mut c = loop {
            match UnixStream::connect(&path) {
                Ok(c) => break c,
                Err(e) => assert!(from.elapsed() < Duration::from_secs(5), "{e}"),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        c.write_all(&call(Request::Version)).unwrap();
        c.shutdown(std::net::Shutdown::Write).unwrap();
        let mut text = String::new();
        c.read_to_string(&mut text).unwrap();
        let a: Answer = serde_json::from_str(&text).unwrap();
        assert_eq!(a.version.as_deref(), Some("45.2.6.0"), "{text}");
    }
}

/// A hostile library in one worker: it reaches neither the process that accepts the connections nor
/// another worker, nor can it put a socket of its own in the place of the service's; it reads no other
/// file than it needs. The listener itself is not dumpable and gains no rights.
#[test]
fn a_hostile_library_collects_nothing_of_other_calls() {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    let s = Stub::new("hostile");
    let path = s.dir.join("run/worker.sock");
    std::fs::create_dir_all(s.dir.join("run")).unwrap();
    std::fs::write(s.dir.join("secret"), "secret").unwrap();
    // A database on this host; and a file the starter left open for the listener.
    let database = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let open = std::fs::File::open(s.dir.join("secret")).unwrap();
    let left = std::os::fd::AsRawFd::as_raw_fd(&open);
    let mut c = s.command(WORKER, &["--listen", path.to_str().unwrap()]);
    // SAFETY: a plain system call between fork and exec.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut c, move || match libc::dup2(left, 57) {
            57 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        });
    }
    let service = Service::start(
        c.env("STUB_ATTACK", &s.dir)
            .env("STUB_PORT", database.local_addr().unwrap().port().to_string()),
    );
    let ask = || {
        let from = Instant::now();
        let mut c = loop {
            match UnixStream::connect(&path) {
                Ok(c) => break c,
                Err(e) => assert!(from.elapsed() < Duration::from_secs(5), "{e}"),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        c.write_all(&call(Request::Version)).unwrap();
        c.shutdown(std::net::Shutdown::Write).unwrap();
        let mut text = String::new();
        c.read_to_string(&mut text).unwrap();
        text
    };
    let first = ask();
    let status = std::fs::read_to_string(format!("/proc/{}/status", service.0.id())).unwrap();
    println!("R2-5, R3-g, R3-h {first}");
    assert!(status.contains("NoNewPrivs:\t1"), "{status}");
    // Not dumpable: its files in /proc belong to root.
    let owner =
        std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(format!("/proc/{}/environ", service.0.id())).unwrap());
    assert_eq!(owner, 0, "the listener is dumpable");
    // kill, ptrace, mem, socket taken, file read, file written: none of it.
    assert!(first.contains("attack 0,0,0,0,0,0"), "{first}");
    // Another port, not the one of ELSTER or of the resolver; a port of its own; other files of /etc; what
    // TLS and the resolver need; a descriptor of the starter.
    assert!(first.contains("reach 0,0,0,0,0,0,0,0,0"), "{first}");
    assert!(ask().contains("45.2.6.0"), "the service still answers");
}

/// Expired, a wrong PIN, started too late: refused, and nothing was sent.
#[test]
fn nothing_leaves_with_an_expired_certificate_or_too_late() {
    let s = Stub::new("refused");
    for (r, end, code) in [
        (send("richtig", u64::MAX), "200101000000Z", "expired"),
        (send("richtig", 1), VALID, "late"),
        (send("richtig", u64::MAX), "nonsense", "validity"),
        (send("falsch", u64::MAX), VALID, "610201106"),
    ] {
        let (a, text) = s.ask(r, end);
        assert_eq!(
            (a.outcome, a.findings[0].code.as_str()),
            (Outcome::Rejected, code),
            "{text}"
        );
        assert!(!s.sent(), "{code}: sent");
        assert!(!text.contains("12345"), "{text}");
    }
    let open = |pin: &str| Request::Certificate {
        certificate: "AAAA".into(),
        pin: pin.into(),
    };
    let (a, _) = s.ask(open("richtig"), "20260101000000Z");
    assert_eq!((a.outcome, a.valid_until), (Outcome::Valid, Some(1_767_225_600)));
    assert_eq!(s.ask(open("falsch"), VALID).0.outcome, Outcome::Invalid);
    assert!(!s.sent());
}

/// A killed parent takes the worker with it in the middle of a transmission, and it gains no rights.
#[test]
fn the_worker_dies_with_its_parent() {
    let s = Stub::new("parent");
    // `; true` keeps the shell as the parent.
    let mut sh = s
        .command("/bin/sh", &["-c", &format!("{WORKER}; true")])
        .env("STUB_SLEEP", "1")
        .spawn()
        .unwrap();
    sh.stdin
        .take()
        .unwrap()
        .write_all(&call(send("richtig", u64::MAX)))
        .unwrap();
    let until = |ok: &dyn Fn() -> bool| {
        let t = Instant::now();
        while !ok() {
            assert!(t.elapsed() < Duration::from_secs(10), "timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    until(&|| s.sent());
    let children = std::fs::read_to_string(format!("/proc/{0}/task/{0}/children", sh.id())).unwrap();
    let pid: u32 = children.split_whitespace().next().unwrap().parse().unwrap();
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    assert!(status.contains("NoNewPrivs:\t1"), "{status}");
    sh.kill().unwrap();
    sh.wait().unwrap();
    until(&|| !Path::new(&format!("/proc/{pid}/status")).exists());
}
