//! Own process: the protection of the process memory (ADR 0055) is on only once a real ERiC worker is
//! configured; an installation without the flag, or with the fake, keeps core dumps and debuggers.

use decuma_ports::eric::{Fake, HERSTELLER_ID, HOME, WORKER, Worker};
use std::os::unix::fs::MetadataExt;

/// The kernel gives /proc/self to root when the process is not dumpable.
fn dumpable() -> bool {
    std::fs::metadata("/proc/self/fd").unwrap().uid() == decuma_eric_worker::own_uid()
}

#[test]
fn only_a_configured_worker_protects_the_process() {
    if decuma_eric_worker::own_uid() == 0 {
        return;
    }
    let exe = std::env::current_exe().unwrap().display().to_string();
    let _fake = Fake::default();
    assert!(dumpable());
    assert!(Worker::from_vars(|_| None).is_err());
    assert!(dumpable(), "a refused configuration changes nothing");
    let vars = move |k: &str| match k {
        HOME => Some("/opt/eric".to_string()),
        HERSTELLER_ID => Some("12345".into()),
        WORKER => Some(exe.clone()),
        _ => None,
    };
    assert!(Worker::from_vars(vars).is_ok());
    assert!(!dumpable());
}
