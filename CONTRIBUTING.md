# Contributing to OpenDecuma

Issues and pull requests are welcome. Bug reports, questions and missing cases go into an issue; for anything larger than a typo, open an issue first, so the approach can be agreed before you build. Security problems never go into a public issue: see `SECURITY.md`.

## Licence and CLA

Code is AGPL-3.0-only; `openapi/` and `sdk/` are Apache-2.0 (`docs/adr/0002-licence.md`). Every contribution needs the Contributor License Agreement (`CLA.md`), which grants Zapiens GmbH, Hostertstraße 16, 53332 Bornheim, Germany the rights to your contribution. You confirm it once, with your first pull request: the CLA check comments on the pull request, and you reply with the sentence it asks for. <!-- leakguard: allow -->

## Principles

- **The user is the declarant.** Every filing is transmitted under the user's own ELSTER access after an explicit release of exactly the values shown. OpenDecuma is a tool for the user's own affairs; it provides general information, not individual tax advice.
- **Deterministic first.** Bookkeeping and filing logic is rule-based and testable. Optional non-deterministic steps (OCR, matching suggestions) plug in through open, provider-agnostic ports you implement (`docs/ports.md`); no core workflow needs a model.
- **API first.** Every capability is a Command before it gets a screen. Agents use the same command layer as the UI; every write is logged with its rationale.
- **Primary sources.** Every rule the software encodes carries its primary source (statute, BMF, ELSTER) with retrieval date.

## Repository layout

| Path | Holds |
|---|---|
| `crates/` | The Rust workspace: `decuma-core` (money, ids, clock), `decuma-commands` (the command layer), `decuma-store` (PostgreSQL, migrations, isolation suite), one crate per domain, `decuma-api`, `decuma-cli` and `decuma-mcp` (the surfaces), `decuma-server` (the `decuma` binary) |
| `app/` | The web app (Svelte), embedded in the binary |
| `openapi/`, `sdk/` | OpenAPI document and SDKs (Python, TypeScript, Rust; `docs/sdk.md`), Apache-2.0 |
| `regelwerk/` | Rule data (Kontenrahmen, Steuerschlüssel, form definitions, Fristen), each entry with its primary source |
| `docs/` | Documentation; decisions in `docs/adr/`, what the product covers in `docs/abdeckung.md` |
| `scripts/` | Repository tooling (`test.sh`, `gate.sh`, `leakguard.py`, `screenshots.sh`, `release.sh`, `orakel/` validators) |
| `tests/` | Tests with synthetic data only |
| `.claude/skills/` | Contributor tooling for coding agents: `domain-tests`, `testing`, `port-knowledge` |

## Rules of the repository

- **Synthetic data only.** No real company, person, customer, supplier, bank account, invoice or filing, not even in tests. Test data lives in `tests/fixtures/` and is obviously fake (Muster GmbH, round amounts).
- **Leak check.** Run `git config core.hooksPath .githooks` once; the pre-commit hook runs `scripts/leakguard.py --staged`. A finding is fixed, never bypassed.
- **Primary sources.** Every tax rule, rate, deadline, threshold or form field in rule data carries its primary source (statute, BMF, ELSTER) with URL and retrieval date; nothing from memory.
- **Tests first for domain logic.** Bookkeeping, tax figures, filings, deadlines and payroll start with a case in `tests/cases/<domain>/*.toml` that cites its source, then the code. One case per equivalence class.
- **Decisions** that change architecture or behaviour are recorded as an ADR in `docs/adr/` before building on them.
- **Language.** English for code, API names and prose; German only for terms of German law, tax and bookkeeping (ADR 0048). Money is a decimal type, never a float.
- **Compatibility.** The REST API under `/v1`, the CLI, the MCP tools and the SDKs follow Semantic Versioning (`docs/sdk.md`): a breaking change needs a new major version. Every user-visible change gets a line in `CHANGELOG.md`.

## Build and test

Needs Rust, Node.js (for the app), Docker (for PostgreSQL 16) and `curl`. The first build takes 5 to 15 minutes; later starts take seconds.

```sh
docker run -d --name decuma-pg -p 127.0.0.1:55432:5432 -e POSTGRES_PASSWORD=postgres postgres:16
export DECUMA_DEV_POSTGRES_URL=postgres://postgres:postgres@127.0.0.1:55432/postgres
(cd app && npm ci && npm run build)
cargo run -- dev --seed muster-gmbh
```

`decuma dev` starts a throwaway instance (own database, dropped on exit) with the synthetic Muster GmbH and prints `api-key`, `address` and a ready `first call` line.

`scripts/test.sh check` while you work, `scripts/test.sh affected` before you open the pull request; `scripts/gate.sh` runs the full local gate. How results are checked (primary sources, case catalogs with a coverage matrix, an independent second derivation, official validators as oracles) and what is not externally verified yet: `docs/verification.md`.
