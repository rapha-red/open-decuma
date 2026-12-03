//! A shipped migration never changes: sqlx compares a checksum over the whole file, and `migrate`
//! refuses every existing database whose applied migration differs (VersionMismatch), even for a
//! comment. `migrations.checksums` holds the checksum of every shipped migration; a changed file
//! fails here. A new migration is added with `UPDATE_MIGRATION_CHECKSUMS=1`, which only appends.

use std::fmt::Write as _;

/// Hex in groups of 4 bytes joined by ':', so no long digit run reads as a tax number to leakguard.
fn hex(bytes: &[u8]) -> String {
    bytes
        .chunks(4)
        .map(|c| {
            c.iter().fold(String::new(), |mut s, b| {
                let _ = write!(s, "{b:02x}");
                s
            })
        })
        .collect::<Vec<_>>()
        .join(":")
}

#[test]
fn a_shipped_migration_never_changes() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations.checksums");
    let recorded = std::fs::read_to_string(path).unwrap_or_default();
    let known: std::collections::BTreeMap<i64, String> = recorded
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let (v, c) = l.split_once(' ').expect("line: <version> <checksum>");
            (v.parse().expect("version"), c.trim().to_owned())
        })
        .collect();
    let mut changed = vec![];
    let mut new = String::new();
    for m in decuma_store::MIGRATOR.iter() {
        let sum = hex(&m.checksum);
        match known.get(&m.version) {
            Some(k) if *k != sum => changed.push(m.version),
            Some(_) => {}
            None => {
                let _ = writeln!(new, "{} {sum}", m.version);
            }
        }
    }
    assert!(
        changed.is_empty(),
        "shipped migrations changed (existing databases would refuse to migrate): {changed:?}; \
         restore them byte for byte and put the change into a new migration"
    );
    if !new.is_empty() {
        assert!(
            std::env::var_os("UPDATE_MIGRATION_CHECKSUMS").is_some(),
            "new migrations without a recorded checksum; run with UPDATE_MIGRATION_CHECKSUMS=1:\n{new}"
        );
        let mut all = recorded;
        if all.is_empty() {
            all.push_str(
                "# version checksum (sha384 of the file as sqlx records it, hex in 4-byte groups); append only\n",
            );
        }
        all.push_str(&new);
        std::fs::write(path, all).unwrap();
    }
}
