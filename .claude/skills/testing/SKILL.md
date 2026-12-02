---
name: testing
description: Which test level to run when (L0 check, L1 affected, L2 full gate, L3 scenarios and oracles) and how the affected selection works. Use before running any test, build or Playwright spec in open-decuma, and to write the test evidence into a report.
---

# Test levels

Run the smallest level that proves your change; a narrow change never runs the whole battery. Domain cases (TDD, case files): skill `domain-tests`. Background: `https://decuma.de/en/docs/developers/verification`.

| Level | Command | When | Takes |
|---|---|---|---|
| L0 | `scripts/test.sh check [base]` | after every edit | seconds once built |
| L1 | `scripts/test.sh affected [base]` | before every commit you report, instead of the full gate | minutes |
| domain loop | `scripts/test.sh quick` | while changing domain logic or rule data | seconds |
| L2 | `scripts/test.sh full` (the gate; browser tests with `GATE_PLAYWRIGHT=1`) | before a merge, by the maintainer | tens of minutes |
| L3 | `scripts/test.sh szenarien`, `scripts/test.sh oracles` | nightly and before a release; oracles also when L1 selects them | minutes |

`base` defaults to `origin/main`; the selection takes `git diff base...HEAD` plus uncommitted and untracked files.

- **L0**: `cargo fmt --check`, clippy (`-D warnings`, all targets) of the changed crates, `npm run check` when `app/` or `openapi/` changed. When `regelwerk/` changed: `scripts/regelwerk-versionen.py`, which fails when a file keeps the version id (art, kennung, gueltig_ab) of a version on base with other content: a loaded version never changes (ADR 0016), a correction gets a new version id. When the selection changed: `scripts/affected.py selftest`.
- **L1**: L0, then with cargo nextest the tests of every changed crate and every workspace crate depending on it (from `cargo metadata`, dev-dependencies included; a change only to an integration test file runs that test binary alone, or its module in the one decuma-server test binary (`tests/main.rs`); a data file under `tests/` or `openapi/` runs the test targets that name its path); the case runner when `decuma-meldung` is affected or `tests/cases/` or `regelwerk/` changed; the Regelwerk check when `regelwerk/` changed; the oracles when `regelwerk/` or `tests/cases/golden/` changed (a format writer whose output changed has a changed golden file); the Playwright specs the change reaches (below), on the desktop project only: the phone project (390 px) runs in L2 (`GATE_PLAYWRIGHT=1`); `PW_PHONE=1` adds it to L1 when you changed layout.
- `AFFECTED_PLAN=1 scripts/test.sh affected` prints the selection with the reason per path and runs nothing (under a second).
- Every step prints one line, `affected: <step> ok 41s, <summary>` or `affected: <step> FAILED 41s, log target/affected/<step>.log` after the failing tests by name; the last line is `affected: all N steps ok` or `affected: FAILED: <steps>`. Put the plan and these lines in your report; never judge a run by a wrapper's exit code or a `| tail` alone.

## Playwright selection (`scripts/affected.map`)

Implemented in `scripts/affected.py`. A changed spec selects itself. A path with a line in `scripts/affected.map` takes it (first matching prefix; `*` every spec, `-` none): `App.svelte` the shell subset (shell, mandant) plus the screens named on its changed lines, global CSS the shell, the route sweep and the screens round, crate sources none (browser tests run when a screen changes). A strings file selects per changed key: the files using the key, then as any app source. Any other app source walks up its runtime importers (type-only imports do not count) to the first screen a spec visits (`/<name>` in the spec) or a mapped file. A file that reaches more than 8 specs (a shared component, `api.ts`) takes the wide subset (shell, mandant, screens) plus the specs that name its texts or test ids; `AFFECTED_ALL=1` runs every spec instead. A path no rule can place selects every spec and the plan says why; add its line to the map.

## Rules

- PostgreSQL: `DECUMA_DEV_POSTGRES_URL` (default `postgres://postgres:postgres@127.0.0.1:55432/postgres`). Test databases are copies of a migrated template; leftovers older than six hours are dropped automatically.
- Playwright: `PW_WORKERS` (default 2 in L1); L1 desktop only (`PW_PHONE=1` for both projects). A seeded instance with a fixed clock starts from a seeded template in about 2 s. A server test on a seed takes a copy of the same template (`seeded(..., Some("<seed>"))` in the test file, `decuma_server::seeded_database`), never `seed()` from scratch. A browser test that checks copy or logic, not the layout, carries `@desktop` in its title: the phone project leaves it out.
- The full gate stays the merge criterion: L1 is the agent's evidence, not a replacement for L2.
