# OpenDecuma

Public repository (private on GitHub until the license and trademark decisions are made, then public). Open-source application layer of Decuma: German bookkeeping and tax stack, operable by humans and MCP-capable agents. Product context and the hosted tiers live in the private `decuma` repo; this repo holds only what is safe and useful for everyone.

## Skills

- `legal-research`: any new legal or format fact into `kb/`, from primary sources.
- `port-knowledge`: anything that comes from the private repos.

## Public-repo discipline

Everything committed here is world-readable forever, including git history. A leak cannot be undone by a later commit.

- Content is generic: statutes, BMF and ELSTER rules, formats, algorithms. Facts about a real company, person, customer, supplier, bank account, invoice or filing stay in the private repos.
- Test data is synthetic and lives in `tests/fixtures/`; identifiers in examples are built at runtime or carry the `leakguard: allow` marker and are obviously fake (Muster GmbH, round amounts).
- `scripts/leakguard.py --staged` runs as pre-commit hook (`git config core.hooksPath .githooks`); CI runs `--all` and `--history`. Every finding is fixed, never bypassed. It reads a private denylist of names from `$DECUMA_LEAK_DENYLIST` or the sibling private repo; that list is never copied here.
- Secrets, `.env`, certificates (`.pfx`, `.p12`) and data exports never enter the repo, not even ignored-and-forced.
- When moving knowledge from a private repo, rewrite it generically and run `leakguard --all` before staging.

## Product rules

- Tier rule: deterministic logic belongs here. Bounded non-deterministic steps (OCR, decision models) only through open, provider-agnostic ports, with no model required for any core workflow. Multi-step agent work belongs to the hosted product.
- Agents act only through the same command layer as the UI; every write is logged with its rationale (GoBD evidence).
- The user is always the declarant: transmission under the user's own ELSTER certificate after an explicit release screen.
- Wording: never "Steuerberater", "KI-Steuerberater" or "Steuer-Coach" for the software or any part of it. General information only; judgment topics (vGA, Rückstellungen, Organschaft, Betriebsaufspaltung) are flagged for a Steuerberater.

## Knowledge and sources

- `kb/` follows OKF v0.2 (see `CONTEXT.md`); validate with `python3 scripts/check_okf.py kb`.
- No German tax law, deadline, threshold, ELSTER Kennzahl or portal behaviour from memory: cite the primary source (gesetze-im-internet.de, BMF, UStAE, AEAO, ELSTER) with URL and retrieval date. Unverified statements carry "[nicht verifiziert]"; judgment calls carry "StB-Frage".

## Conventions

- English prose in code, docs and commits; German terms for legal and tax concepts without a precise English equivalent (Voranmeldung, Vorsteuer, Kennzahl, Kontenrahmen, Gesellschafterbeschluss). The kb content itself is German.
- Money is a decimal type, never float.
- No em dashes in generated documents.
- Open decisions are ADRs in `docs/adr/`; record the decision there before building on it.
