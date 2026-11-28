# Contributing to OpenDecuma

OpenDecuma is not open for outside contributions yet: pull requests cannot be accepted until a Contributor License Agreement (CLA) is in place. The CLA will be published in this repository before contributions open. Issues (bug reports, questions, missing cases) are welcome now.

## Before you start

- Open an issue first for anything larger than a typo, so the approach can be agreed before you build.
- Security problems: never in a public issue; see `SECURITY.md`.

## Licence and CLA

Code is AGPL-3.0-only; `openapi/` and `sdk/` are Apache-2.0 (`docs/adr/0002-licence.md`). Once contributions open, every contribution needs the CLA, accepted once on your first pull request.

## Rules of the repository

- **Synthetic data only.** No real company, person, customer, supplier, bank account, invoice or filing, not even in tests. Test data lives in `tests/fixtures/` and is obviously fake (Muster GmbH, round amounts).
- **Leak check.** Run `git config core.hooksPath .githooks` once; the pre-commit hook runs `scripts/leakguard.py --staged`. A finding is fixed, never bypassed.
- **Primary sources.** Every tax rule, rate, deadline, threshold or form field in rule data carries its primary source (statute, BMF, ELSTER) with URL and retrieval date; nothing from memory.
- **Tests first for domain logic.** Bookkeeping, tax figures, filings, deadlines and payroll start with a case in `tests/cases/<domain>/*.toml` that cites its source, then the code. One case per equivalence class.
- **Decisions** that change architecture or behaviour are recorded as an ADR in `docs/adr/` before building on them.
- **Language.** English for code, API names and prose; German only for terms of German law, tax and bookkeeping (ADR 0048). Money is a decimal type, never a float.

## Checks

`scripts/test.sh check` while you work, `scripts/test.sh affected` before you open the pull request; `scripts/gate.sh` runs the full local gate (`docs/verification.md`).
