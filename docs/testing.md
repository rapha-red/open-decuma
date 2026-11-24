# Testing

Domain logic (bookkeeping, tax calculation, filings, Fristen) is proven by the domain test kit (ADR 0038); how to work with it: skill `.claude/skills/domain-tests`.

| What | Where | Runs |
|---|---|---|
| Case files, one per equivalence class, with kb source and norm | `tests/cases/<domain>/*.toml` | `cargo test -p decuma-meldung --test cases` |
| Ported case catalog of the knowledge base, disagreements with our derivation | `tests/cases/katalog/` | same binary |
| Invariants over generated inputs (balance, Storno, hash, Soll = Ist per year, rounding, holidays) | `crates/decuma-meldung/tests/cases/invarianten.rs` | same binary |
| Coverage of every rule-data item by cases, allowlist with reasons | `docs/testing/coverage.md`, `tests/cases/abdeckung-ausnahmen.toml` | same binary |
| Golden files of format writers | `tests/cases/golden/` | same binary |
| Engine mechanics on a synthetic definition, the full Fristen table | unit tests in `decuma-meldung`, `decuma-mandant` | `cargo test` |
| One database test per acceptance criterion, security guards | `crates/decuma-server/tests/` | `cargo test` (PostgreSQL) |
| Browser paths | `app/tests/` | Playwright |

Everything runs locally; `scripts/gate.sh` runs leakguard, fmt, clippy, the Regelwerk check, the case suite, all tests, the app build and Playwright, and waits while the machine is busy. Report the summary lines of the run, not an exit code. `UPDATE_SNAPSHOTS=1` rewrites generated files (coverage matrix, golden files, snapshots).
