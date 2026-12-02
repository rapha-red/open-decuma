//! The ERiC worker (ADR 0055): reads one request, loads the official library, answers once, ends.

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod landlock;
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod library;
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod seccomp;

/// Set by [`listen`] for its workers: Landlock is required there.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
const SERVICE: &str = "DECUMA_ERIC_SERVICE";

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn main() {
    use decuma_eric_worker::{Answer, Call, MAX_REQUEST, Outcome};
    use std::io::{Read, Write};

    // A panic message could quote a request.
    std::panic::set_hook(Box::new(|_| {}));
    // What whoever started this process left open is nothing to the library.
    if !library::close_inherited() {
        std::process::exit(3);
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let [flag, path] = &args[..]
        && flag == "--listen"
    {
        listen(path.as_ref());
    }
    if !library::confine() {
        std::process::exit(3);
    }
    let Some(log) = library::LogDirectory::open() else {
        std::process::exit(3);
    };
    // Before any other thread and before the request is read.
    if !log.confine(std::env::var_os(SERVICE).is_some()) {
        drop(log);
        std::process::exit(3);
    }
    library::end_in_time();
    let mut text = String::new();
    let read = std::io::stdin().take(MAX_REQUEST + 1).read_to_string(&mut text);
    let answer = match read {
        Ok(n) if n as u64 <= MAX_REQUEST => match serde_json::from_str::<Call>(&text) {
            Ok(c) => library::run(c, &log),
            Err(_) => Answer::with(Outcome::Setup, "request", "the request is not readable"),
        },
        _ => Answer::with(Outcome::Setup, "request", "the request is too large or no text"),
    };
    drop(log);
    let out = serde_json::to_string(&answer).unwrap_or_default();
    let written = std::io::stdout().write_all(out.as_bytes()).is_ok();
    std::process::exit(if written { 0 } else { 4 });
}

/// Workers at once; the next connection waits in the queue of the socket (the server has four).
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
const WORKERS: usize = 8;

/// One worker per connection, under the user of this process: the server of another user connects
/// (`DECUMA_ERIC_WORKER=unix:<path>`), so it can neither read the worker's files nor the other way round.
/// Who reaches the socket is decided by its directory. This process never reads a request: the
/// certificate is only in the worker of its call. The library there reaches neither this process nor
/// another worker ([`landlock`]), and none of this group gains rights or can be debugged.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn listen(path: &std::path::Path) -> ! {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Condvar, Mutex};
    let serve = || -> std::io::Result<()> {
        if landlock::version() == 0 {
            return Err(std::io::Error::other(
                "this kernel offers no Landlock (Linux 5.13 and later)",
            ));
        }
        if !library::guarded() {
            return Err(std::io::Error::other("the process cannot be protected"));
        }
        let _ = std::fs::remove_file(path);
        let listener = std::os::unix::net::UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
        let program = std::env::current_exe()?;
        let running = Arc::new((Mutex::new(0usize), Condvar::new()));
        for c in listener.incoming() {
            let c = c?;
            let (count, ended) = &*running;
            {
                let full = count.lock().expect("the count");
                *ended.wait_while(full, |n| *n >= WORKERS).expect("the count") += 1;
            }
            let (i, o): (std::os::fd::OwnedFd, std::os::fd::OwnedFd) = (c.try_clone()?.into(), c.into());
            // This thread is the parent the worker dies with; another one waits for its end.
            let child = std::process::Command::new(&program)
                .env(SERVICE, "1")
                .stdin(i)
                .stdout(o)
                .stderr(std::process::Stdio::null())
                .spawn();
            let running = running.clone();
            std::thread::spawn(move || {
                match child {
                    Ok(mut child) => drop(child.wait()),
                    Err(e) => eprintln!("the worker does not start: {e}"),
                }
                *running.0.lock().expect("the count") -= 1;
                running.1.notify_one();
            });
        }
        Ok(())
    };
    if let Err(e) = serve() {
        eprintln!("{}: {e}", path.display());
    }
    std::process::exit(3)
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
fn main() {
    eprintln!("the official library is offered for Linux x86_64 only");
    std::process::exit(3);
}
