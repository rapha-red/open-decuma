# OpenDecuma

Open-source German bookkeeping and tax stack for small companies (GmbH, UG, GbR) and the self-employed (Freiberufler, Gewerbetreibende): ledger with SKR03/SKR04, document intake, bank import, booking rules, Umsatzsteuer-Voranmeldung, annual filings and exports, operable by people and by any MCP-capable agent through a web UI, a REST API, a CLI and an MCP server.

OpenDecuma is the free, self-hosted application layer of Decuma. Everything deterministic lives here; no model call is required for any core workflow.

> **Status: pre-alpha.** No release and no stable API yet; data formats and names can still change between commits. Do not keep real books in it yet. Decisions are in `docs/adr/`.

## What works today

- Ledger: SKR03 and SKR04, immutable Journal, Belege, bank import and Abgleich, Rechnungen and E-Rechnung, Kassenbuch, foreign currency (ADR 0024, 0027 to 0031).
- Filings: Umsatzsteuer-Voranmeldung, Zusammenfassende Meldung, Lohnsteuer-Anmeldung, yearly returns, Jahresabschluss and E-Bilanz data, each computed from the Journal and released bound to a hash (ADR 0025, 0034, 0040, 0042, 0043). Transmission is by hand in Mein ELSTER: the app shows the released values to type in.
- Auswertungen, DATEV-Format export and data for the tax audit (ADR 0032, 0035).
- Team, Berater access, Regeln, webhooks and the approval policy (ADR 0020, 0030, 0052).
- REST, CLI, MCP and SDKs over the same command layer (ADR 0018, 0033, 0046).

What is not supported is listed, never computed silently: `docs/ustva-2026-nicht-unterstuetzt.md`, `docs/lohn-nicht-unterstuetzt.md`, `docs/jahreserklaerung-nicht-unterstuetzt.md`.

## What it is not

- Not tax advice and not a Steuerberater (see the disclaimer below).
- Not an AI product: no model provider, prompt or agent is built in. It provides the ports, the tool catalogue, dry run and approval policy to connect your own (`docs/ports.md`, ADR 0049).
- Not a direct ELSTER transmission yet: ERiC is never distributed with this code (ADR 0009); transmission through it with your own certificate is not built.

## Principles

- **The user is the declarant.** Every filing is transmitted under the user's own ELSTER access after an explicit release step. OpenDecuma is a tool for the user's own affairs; it provides general information, not individual tax advice.
- **Deterministic first.** Bookkeeping and filing logic is rule-based and testable. No AI feature is built in: optional non-deterministic steps (OCR, matching suggestions) plug in through open, provider-agnostic ports you implement (`docs/ports.md`).
- **Agents use the same command layer as the UI.** No hidden paths; every write is logged with its rationale.
- **Primary sources.** Every rule the software encodes carries its primary source (statute, BMF, ELSTER) with retrieval date.

## Repository layout

| Path | Holds |
|---|---|
| `crates/` | The Rust workspace: `decuma-core` (money, ids, clock), `decuma-commands` (the command layer), `decuma-store` (PostgreSQL, migrations, isolation suite), one crate per domain, `decuma-api`, `decuma-cli` and `decuma-mcp` (the surfaces), `decuma-server` (the `decuma` binary) |
| `openapi/`, `sdk/` | OpenAPI document and SDKs (Python, TypeScript, Rust; `docs/sdk.md`), Apache-2.0 |
| `docs/adr/` | Architecture and product decisions |
| `scripts/` | Repository tooling (`test.sh`, `gate.sh`, `leakguard.py`, `orakel/` validators) |
| `tests/` | Tests with synthetic data only |
| `.claude/skills/` | Contributor tooling for coding agents: `domain-tests`, `testing`, `port-knowledge` |

## Run it on your own machine

```sh
git clone https://github.com/rapha-red/open-decuma decuma && cd decuma
sh deploy/setup.sh      # checks the machine, asks four questions, starts Decuma, prints the link for the first account
```

Needs a Linux machine (or macOS, or Windows with WSL 2) with Docker and Compose 2.23 or later, `curl`, 3 GB of memory and 6 GB of free disk for the first build; no account anywhere and no service of the maintainer. `docs/self-hosting.md` covers the setup, the manual way, backups, TLS and upgrades.

## Build on it: first calls in five minutes

Needs Rust, Docker (for PostgreSQL 16) and `curl`. The first build takes 5 to 15 minutes; later starts take seconds.

```sh
git clone https://github.com/rapha-red/open-decuma decuma && cd decuma
docker run -d --name decuma-pg -p 127.0.0.1:55432:5432 -e POSTGRES_PASSWORD=postgres postgres:16
export DECUMA_DEV_POSTGRES_URL=postgres://postgres:postgres@127.0.0.1:55432/postgres
cargo run -- dev --seed muster-gmbh
```

`decuma dev` starts a throwaway instance (own database, dropped on exit) with the synthetic Muster GmbH and prints `api-key`, `address` and a ready `first call` line. In a second terminal, with those two values:

```sh
export DECUMA_URL=http://127.0.0.1:<port> DECUMA_API_KEY=<api-key>

# REST: every Command is POST /v1/commands/<name>, every query POST /v1/queries/<name>, body {"payload": {...}}
curl -s -X POST "$DECUMA_URL/v1/queries/journal.list" -H "Authorization: Bearer $DECUMA_API_KEY" \
  -H 'Content-Type: application/json' -d '{"payload": {"pro_seite": 5}}'

# CLI: one subcommand per Command and query; --help shows its payload fields
target/debug/decuma journal.list --per-page 5

# SDKs (Python, TypeScript, Rust): an agent loop that dry-runs, executes and stops for a human
python3 sdk/python/examples/agent.py

# MCP: stdio for a local client, or Streamable HTTP at $DECUMA_URL/mcp with the same bearer
target/debug/decuma mcp
```

Where to go next: `docs/sdk.md` (SDKs, errors, idempotency, events by webhook or by polling, the agent loop), `$DECUMA_URL/v1/openapi.json` (every operation with its schemas), `decuma --help`. A refusal is `application/problem+json` with a stable `code`, a `detail` and a `next_step` that says what to do.

`cargo test --workspace` runs every test against throwaway databases on the same PostgreSQL; `scripts/test.sh` has the faster levels. A server installation runs `decuma migrate` (owner role, `DECUMA_OWNER_DATABASE_URL`) and `decuma serve` (application role, `DECUMA_DATABASE_URL`); the roles are described in ADR 0016. `docs/self-hosting.md` covers a full installation (the setup script, Docker Compose by hand or the binary, configuration, backups, TLS, upgrades).

## Verification

How results are checked (primary sources, case catalogs with a coverage matrix, an independent second derivation, official validators as oracles) and what is not externally verified yet: `docs/verification.md`. Run the checks locally with `scripts/gate.sh`.

## Contributing

Not open for contributions yet; issues are welcome. How contributions will work, and the rules of the repository: `CONTRIBUTING.md`. Security problems: `SECURITY.md`.

## Disclaimer

OpenDecuma is software, not a Steuerberatung. Its content is general information on the law as cited and is not reviewed by a Steuerberater. Check every result before filing; for questions that need a judgment on your individual case, consult a Steuerberater.

## License

AGPL-3.0 (`LICENSE`), except `openapi/` and `sdk/`, which are Apache-2.0 (ADR 0002).

### Third-party material

| Files | Material | Terms |
|---|---|---|
| `regelwerk/abschluss-ebilanz-2025-01-01.toml` (element names and structure), `regelwerk/abschluss-ebilanz_bezeichnung-2025-01-01.toml` (German labels) | Edited extract of the E-Bilanz taxonomy 6.9 (HGB taxonomy de-gaap-ci-2025-04-01), (c) XBRL Deutschland e.V. - see http://www.xbrl.de; converted to TOML, names and labels unchanged | XBRL Deutschland e.V. Disclaimer (http://www.xbrl.de/taxonomies/2025-04-01/XBRL-de_Disclaimer.pdf), not the repository licence; each file keeps the original notice (`decuma regelwerk-pruefen` refuses taxonomy data without it) |
| `crates/decuma-buchhaltung/assets/LiberationSans-Regular.ttf` | Liberation Sans Regular (Liberation Fonts 2.x, unmodified), embedded in generated PDFs; (c) 2010 Google Corporation, (c) 2012 Red Hat, Inc. | SIL Open Font License 1.1 (`crates/decuma-buchhaltung/assets/LICENSE-LiberationSans.txt`) |
