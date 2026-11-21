# OpenDecuma

Open-source German bookkeeping and tax stack for small companies (GmbH, UG, GbR) and the self-employed (Freiberufler, Gewerbetreibende): ledger with SKR03/SKR04, document intake, bank import, booking rules, Umsatzsteuer-Voranmeldung, annual filings and exports, operable by people and by any MCP-capable agent through a web UI, a REST API, a CLI and an MCP server.

OpenDecuma is the free, self-hosted application layer of Decuma. Everything deterministic lives here; no model call is required for any core workflow.

> **Status: pre-alpha scaffolding.** No release, no stable API, nothing to install yet. The technology stack, the license and the first module are open decisions, see `docs/adr/`.

## Principles

- **The user is the declarant.** Every filing is transmitted under the user's own ELSTER access after an explicit release step. OpenDecuma is a tool for the user's own affairs; it provides general information, not individual tax advice.
- **Deterministic first.** Bookkeeping and filing logic is rule-based and testable. Optional non-deterministic steps (OCR, matching suggestions) plug in through open, provider-agnostic ports.
- **Agents use the same command layer as the UI.** No hidden paths; every write is logged with its rationale.
- **Primary sources.** Every legal or format statement in `kb/` cites the statute, BMF, ELSTER or another primary source with retrieval date.

## Repository layout

| Path | Holds |
|---|---|
| `kb/` | Knowledge base (German tax and accounting law, with sources), OKF v0.2 |
| `docs/adr/` | Architecture and product decisions |
| `scripts/` | Repository tooling (`leakguard.py`, `check_okf.py`) |
| `tests/` | Tests with synthetic data only |
| `.claude/skills/` | Agent skills: `legal-research`, `port-knowledge` |

## Contributing

Not open for contributions yet. Before any commit, run `git config core.hooksPath .githooks`: the pre-commit hook runs `scripts/leakguard.py`, which blocks secrets, personal and company identifiers and real data files.

## Disclaimer

OpenDecuma is software, not a Steuerberatung. Content in `kb/` is general information on the law as cited and is not reviewed by a Steuerberater. Check every result before filing; for questions that need a judgment on your individual case, consult a Steuerberater.

## License

Not yet decided (see `docs/adr/0001-open-decisions.md`). Until a license file is added, all rights are reserved.
