# OpenDecuma

Open-source German bookkeeping and tax stack for small companies (GmbH, UG, GbR) and the self-employed (Freiberufler, Gewerbetreibende): ledger with SKR03/SKR04, document intake, bank import, booking rules, Umsatzsteuer-Voranmeldung, annual filings and exports, operable by people and by any MCP-capable agent through a web UI, a REST API, a CLI and an MCP server.

OpenDecuma is the free, self-hosted application layer of Decuma. Everything deterministic lives here; no model call is required for any core workflow.

> **Status: pre-alpha.** No release and no stable API yet. Decisions are in `docs/adr/`.

## Principles

- **The user is the declarant.** Every filing is transmitted under the user's own ELSTER access after an explicit release step. OpenDecuma is a tool for the user's own affairs; it provides general information, not individual tax advice.
- **Deterministic first.** Bookkeeping and filing logic is rule-based and testable. Optional non-deterministic steps (OCR, matching suggestions) plug in through open, provider-agnostic ports.
- **Agents use the same command layer as the UI.** No hidden paths; every write is logged with its rationale.
- **Primary sources.** Every rule the software encodes carries its primary source (statute, BMF, ELSTER) with retrieval date.

## Repository layout

| Path | Holds |
|---|---|
| `crates/` | The Rust workspace: `decuma-core` (money, ids, clock), `decuma-store` (PostgreSQL, migrations, isolation suite), `decuma-server` (the `decuma` binary) |
| `openapi/`, `sdk/` | OpenAPI document and SDKs, Apache-2.0 |
| `docs/adr/` | Architecture and product decisions |
| `scripts/` | Repository tooling (`leakguard.py`) |
| `tests/` | Tests with synthetic data only |
| `.claude/skills/` | Agent skills: `port-knowledge` |

## Run it on your own machine

```sh
git clone https://github.com/rapha-red/open-decuma decuma && cd decuma
sh deploy/setup.sh      # checks the machine, asks four questions, starts Decuma, prints the link for the first account
```

Needs Docker with Compose; no account anywhere and no service of the maintainer. `docs/self-hosting.md` covers the setup, the manual way, backups, TLS and upgrades.

## Run it locally for development

Needs Rust and a local PostgreSQL 16 whose superuser URL is in `DECUMA_DEV_POSTGRES_URL`, for example a container: `docker run -d -p 127.0.0.1:55432:5432 -e POSTGRES_PASSWORD=postgres postgres:16` with `DECUMA_DEV_POSTGRES_URL=postgres://postgres:postgres@127.0.0.1:55432/postgres`.

```sh
cargo run -- dev --seed muster-gmbh      # throwaway instance on a free port; prints address and database
cargo test --workspace                   # every test runs against throwaway local databases
```

A server installation runs `decuma migrate` (owner role, `DECUMA_OWNER_DATABASE_URL`) and `decuma serve` (application role, `DECUMA_DATABASE_URL`); the roles are described in ADR 0016. `docs/self-hosting.md` covers a full installation (the setup script, Docker Compose by hand or the binary, configuration, backups, TLS, upgrades).

## Verification

How results are checked (primary sources, case catalogs with a coverage matrix, an independent second derivation, official validators as oracles) and what is not externally verified yet: `docs/verification.md`. Run the checks locally with `scripts/gate.sh`.

## Contributing

Not open for contributions yet. Before any commit, run `git config core.hooksPath .githooks`: the pre-commit hook runs `scripts/leakguard.py`, which blocks secrets, personal and company identifiers and real data files.

## Disclaimer

OpenDecuma is software, not a Steuerberatung. Its content is general information on the law as cited and is not reviewed by a Steuerberater. Check every result before filing; for questions that need a judgment on your individual case, consult a Steuerberater.

## License

AGPL-3.0 (`LICENSE`), except `openapi/` and `sdk/`, which are Apache-2.0 (ADR 0002).

### Third-party material

| Files | Material | Terms |
|---|---|---|
| `regelwerk/abschluss-ebilanz-2025-01-01.toml` (element names and structure), `regelwerk/abschluss-ebilanz_bezeichnung-2025-01-01.toml` (German labels) | Edited extract of the E-Bilanz taxonomy 6.9 (HGB taxonomy de-gaap-ci-2025-04-01), (c) XBRL Deutschland e.V. - see http://www.xbrl.de; converted to TOML, names and labels unchanged | XBRL Deutschland e.V. Disclaimer (http://www.xbrl.de/taxonomies/2025-04-01/XBRL-de_Disclaimer.pdf), not the repository licence; each file keeps the original notice (`decuma regelwerk-pruefen` refuses taxonomy data without it) |
