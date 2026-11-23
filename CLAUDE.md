# OpenDecuma

Public repository (private on GitHub until the license and trademark decisions are made, then public). Open-source application layer of Decuma: German bookkeeping and tax stack, operable by humans and MCP-capable agents. Product context and the hosted tiers live in the private `decuma` repo; this repo holds only what is safe and useful for everyone.

## Skills

- `legal-research` now lives in `../decuma-plugin/skills/`, with the knowledge base it writes to.
- `port-knowledge`: anything that comes from the private repos.

## Public-repo discipline

Everything committed here is world-readable forever, including git history. A leak cannot be undone by a later commit.

- Content is generic: statutes, BMF and ELSTER rules, formats, algorithms. Facts about a real company, person, customer, supplier, bank account, invoice or filing stay in the private repos.
- Test data is synthetic and lives in `tests/fixtures/`; identifiers in examples are built at runtime or carry the `leakguard: allow` marker and are obviously fake (Muster GmbH, round amounts).
- `scripts/leakguard.py --staged` runs as pre-commit hook (`git config core.hooksPath .githooks`); CI runs `--all` and `--history`. Every finding is fixed, never bypassed. It reads a private denylist of names from `$DECUMA_LEAK_DENYLIST` or the sibling private repo; that list is never copied here.
- Secrets, `.env`, certificates (`.pfx`, `.p12`) and data exports never enter the repo, not even ignored-and-forced.
- When moving knowledge from a private repo, rewrite it generically and run `leakguard --all` before staging.

## Product rules

- Tier rule: deterministic logic belongs here. Bounded non-deterministic steps (OCR, decision models) only through open, provider-agnostic ports, with no model required for any core workflow. Multi-step agent work belongs to the hosted product. A self-hosted installation depends on no service of the maintainer.
- Vocabulary: Mandant, Betrieb, Eingang, Vorgang, Beleg, Vorschlag, Rückfrage, Buchung, Storno, Meldung, Freigabe, Übermittlung, Prüfvermerk, Regel, Command, Event. Use these names in code and text.
- API first: every capability is a command before it gets a screen. Agents act only through the same command layer as the UI; every write is logged with its rationale (GoBD evidence).
- Nothing is shown that does not exist: a capability that depends on an outside grant sits behind a feature flag of the installation (ADR 0015).
- The Mandant is always the declarant. A filing is transmitted only after a human of the Mandant released exactly the values shown (release bound to their hash, one release per transmission). Ways in this repository: by hand in the official portal, and ERiC with the user's own certificate. ERiC is never in the repository or an image.
- Buchungen are immutable; a correction is a Storno plus a new Buchung. Every Buchung cites a Beleg or an Eigenbeleg. Every filing figure is computed from Buchungen.
- Wording: never "Steuerberater", "KI-Steuerberater" or "Steuer-Coach" for the software or any part of it; "Hinweis", never "Beratung"; address the user with "du". General information only; judgment topics (vGA, Rückstellungen, Organschaft, Betriebsaufspaltung) are flagged to the user, never decided.

## Knowledge and sources

- The knowledge base moved to the private repository `decuma-plugin` (`kb/`, OKF v0.2). Rule data in this repository (Kontenrahmen, Steuerschlüssel, form definitions, deadlines) carries its primary source itself: URL and retrieval date per entry, enforced in CI.
- No German tax law, deadline, threshold, ELSTER Kennzahl or portal behaviour from memory: cite the primary source (gesetze-im-internet.de, BMF, UStAE, AEAO, ELSTER) with URL and retrieval date. Unverified statements carry "[nicht verifiziert]"; judgment calls carry "StB-Frage".

## Conventions

- English prose in code, docs and commits; German terms for legal and tax concepts without a precise English equivalent (Voranmeldung, Vorsteuer, Kennzahl, Kontenrahmen, Gesellschafterbeschluss). The kb content itself is German.
- Money is a decimal type, never float.
- No em dashes in generated documents.
- Decisions are ADRs in `docs/adr/` (index in its README, open points in 0001); record a decision there before building on it.
