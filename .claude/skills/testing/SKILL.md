---
name: testing
description: Which test level to run when (L0 check, L1 affected, L2 full gate, L3 scenarios and oracles) and how the affected selection works. Use before running any test, build or Playwright spec in open-decuma, and to write the test evidence into a report.
---

# Test levels

Run the smallest level that proves your change; a narrow change never runs the whole battery. Domain cases (TDD, case files): skill `domain-tests`. Background: `docs/verification.md`.

| Level | Command | When | Takes |
|---|---|---|---|
| L0 | `scripts/test.sh check [base]` | after every edit | seconds once built |
| L1 | `scripts/test.sh affected [base]` | before every commit you report, instead of the full gate | minutes |
| domain loop | `scripts/test.sh quick` | while changing domain logic or rule data | seconds |
| L2 | `scripts/test.sh full` (the gate) | once per merge train, by the orchestrator only | tens of minutes |
| L3 | `scripts/test.sh szenarien`, `scripts/test.sh oracles` | nightly and before a release; oracles also when L1 selects them | minutes |

`base` defaults to `origin/main`; the selection takes `git diff base...HEAD` plus uncommitted and untracked files.

- **L0**: `cargo fmt --check`, clippy (`-D warnings`, all targets) of the changed crates, `npm run check` when `app/` or `openapi/` changed.
- **L1**: L0, then with cargo nextest the tests of every changed crate and every workspace crate depending on it (from `cargo metadata`, dev-dependencies included); the case runner when `decuma-meldung` is affected or `tests/cases/` or `regelwerk/` changed; the Regelwerk check when `regelwerk/` changed; the oracles when `regelwerk/` or `tests/cases/golden/` changed (a format writer whose output changed has a changed golden file); the Playwright specs `scripts/affected.map` names for the changed paths.
- `AFFECTED_PLAN=1 scripts/test.sh affected` prints the selection and runs nothing. Put its output and the summary lines (`Summary [...] N tests run: N passed`, `domain cases: ...`, Playwright `N passed`) in your report.

## Playwright selection (`scripts/affected.map`)

A changed spec selects itself; a screen `app/src/screens/<Name>.svelte` selects the specs whose routes contain `/<name>`; other paths take the first matching prefix line of the map (`*` every spec, `-` none). An unmatched path selects every spec, so an incomplete map costs time, never coverage. When you add a screen, a strings file or a crate with its own spec, add its line.

## Rules

- PostgreSQL: `DECUMA_DEV_POSTGRES_URL` (default `postgres://postgres:postgres@127.0.0.1:55432/postgres`). Test databases are copies of a migrated template; leftovers older than six hours are dropped automatically.
- Playwright: `PW_WORKERS` (default 2 in L1). A seeded instance with a fixed clock starts from a seeded template in about 2 s.
- The full gate stays the merge criterion: L1 is the agent's evidence, not a replacement for L2.
