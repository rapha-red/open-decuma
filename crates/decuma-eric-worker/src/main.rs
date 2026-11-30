//! The ERiC worker (ADR 0055): reads one request, loads the official library, answers once, ends.

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod library;

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn main() {
    use decuma_eric_worker::{Answer, MAX_REQUEST, Outcome, Request};
    use std::io::{Read, Write};

    // A panic message could quote a request.
    std::panic::set_hook(Box::new(|_| {}));
    if !library::confine() {
        std::process::exit(3);
    }
    let own_directory = library::empty_directory();
    let mut text = String::new();
    let read = std::io::stdin().take(MAX_REQUEST + 1).read_to_string(&mut text);
    let answer = match read {
        Ok(n) if n as u64 <= MAX_REQUEST => match serde_json::from_str::<Request>(&text) {
            Ok(r) => library::run(r),
            Err(_) => Answer::with(Outcome::Setup, "request", "the request is not readable"),
        },
        _ => Answer::with(Outcome::Setup, "request", "the request is too large or no text"),
    };
    if own_directory {
        library::clear_directory();
    }
    let out = serde_json::to_string(&answer).unwrap_or_default();
    let written = std::io::stdout().write_all(out.as_bytes()).is_ok();
    std::process::exit(if written { 0 } else { 4 });
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
fn main() {
    eprintln!("the official library is offered for Linux x86_64 only");
    std::process::exit(3);
}
