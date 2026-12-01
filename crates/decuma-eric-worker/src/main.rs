//! The ERiC worker (ADR 0055): reads one request, loads the official library, answers once, ends.

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod library;

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn main() {
    use decuma_eric_worker::{Answer, Call, MAX_REQUEST, Outcome};
    use std::io::{Read, Write};

    // A panic message could quote a request.
    std::panic::set_hook(Box::new(|_| {}));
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

/// One worker per connection, under the user of this process: the server of another user connects
/// (`DECUMA_ERIC_WORKER=unix:<path>`), so it can neither read the worker's files nor the other way round.
/// Who reaches the socket is decided by its directory.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn listen(path: &std::path::Path) -> ! {
    use std::os::unix::fs::PermissionsExt;
    let serve = || -> std::io::Result<()> {
        let _ = std::fs::remove_file(path);
        let listener = std::os::unix::net::UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
        let program = std::env::current_exe()?;
        for c in listener.incoming() {
            let c = c?;
            let (i, o): (std::os::fd::OwnedFd, std::os::fd::OwnedFd) = (c.try_clone()?.into(), c.into());
            // This thread is the parent the worker dies with; another one waits for its end.
            match std::process::Command::new(&program).stdin(i).stdout(o).spawn() {
                Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
                Err(e) => eprintln!("the worker does not start: {e}"),
            }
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
