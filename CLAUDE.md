# OpenDecuma

Public repository. Open-source application layer of Decuma: German bookkeeping and tax stack, operable by humans and MCP-capable agents. Product context of the hosted product is kept elsewhere; this repo holds only what is safe and useful for everyone, and builds, runs and self-hosts on its own (`https://decuma.de/en/docs/self-hosting`).

## Skills

- `legal-research` lives with the knowledge base it writes to, outside this repository.
- `port-knowledge`: anything that comes from a private source.

## Public-repo discipline

Everything committed here is world-readable forever, including git history. A leak cannot be undone by a later commit.

- Content is generic: statutes, BMF and ELSTER rules, formats, algorithms. Facts about a real company, person, customer, supplier, bank account, invoice or filing never enter this repo.
- Test data is synthetic and lives in `tests/fixtures/`; identifiers in examples are built at runtime or carry the `leakguard: allow` marker and are obviously fake (Muster GmbH, round amounts).
- `scripts/leakguard.py --staged` runs as pre-commit hook (`git config core.hooksPath .githooks`); the local gate (`scripts/gate.sh`; GitHub Actions are off) runs `--all`; run `--history` before a push. Every finding is fixed, never bypassed. It reads a private denylist of names from the file in `$DECUMA_LEAK_DENYLIST` (export it, or set it once per checkout with `git config decuma.leakDenylist <file>`; the summary line must say "with denylist"); that list is never copied here.
- Secrets, `.env`, certificates (`.pfx`, `.p12`) and data exports never enter the repo, not even ignored-and-forced.
- When moving knowledge from a private source, rewrite it generically and run `leakguard --all` before staging.

## Product rules

- Tier rule: deterministic logic belongs here. Bounded non-deterministic steps (OCR, decision models) only through open, provider-agnostic ports, with no model required for any core workflow. Multi-step agent work belongs to the hosted product. A self-hosted installation depends on no service of the maintainer.
- Vocabulary (ADR 0048): names of the public surface are English (Commands `area.verb`, fields, events, codes, env vars, CLI, SDK); German only for terms of German law, tax and bookkeeping without a precise English equivalent, and when in doubt (Mandant, Beleg, Buchung, Storno, Voranmeldung, Kennzahl, Kontenrahmen, Steuerschlüssel, Bescheid, Frist, Betrieb, Konto, Gesellschafter, tax and form names). Product concepts are English: case (Vorgang), inbox (Eingang), question (Rückfrage), proposal (Vorschlag), release (Freigabe), rule (Regel), filing (Meldung), transmission (Übermittlung), Command, Event. New names follow `scripts/rename/map.json`.
- API first: every capability is a command before it gets a screen. Agents act only through the same command layer as the UI; every write is logged with its rationale (GoBD evidence).
- Nothing is shown that does not exist: a capability that depends on an outside grant sits behind a feature flag of the installation (ADR 0015).
- The Mandant is always the declarant. A filing is transmitted only after a human of the Mandant released exactly the values shown (release bound to their hash, one release per transmission). Ways in this repository: by hand in the official portal, and ERiC with the user's own certificate. ERiC is never in the repository or an image.
- Buchungen are immutable; a correction is a Storno plus a new Buchung. Every Buchung cites a Beleg or an Eigenbeleg. Every filing figure is computed by a versioned Formulardefinition from recorded facts: Buchungen, or typed records changed only by Commands (ADR 0037); nobody types a Kennzahl.
- Wording: never "Steuerberater", "KI-Steuerberater" or "Steuer-Coach" for the software or any part of it; "Hinweis", never "Beratung"; address the user with "du". General information only; judgment topics (vGA, Rückstellungen, Organschaft, Betriebsaufspaltung) are flagged to the user, never decided.

## Knowledge and sources

- The knowledge base (`kb/`, OKF v0.2) is kept in a separate repository; its verified documents are published at https://decuma.de/kb. `quelle` paths in the app point into it. Rule data in this repository (Kontenrahmen, Steuerschlüssel, form definitions, deadlines) carries its primary source itself: URL and retrieval date per entry, enforced by the Regelwerk check of the local gate.
- No German tax law, deadline, threshold, ELSTER Kennzahl or portal behaviour from memory: cite the primary source (gesetze-im-internet.de, BMF, UStAE, AEAO, ELSTER) with URL and retrieval date. Unverified statements carry "[nicht verifiziert]"; judgment calls carry "StB-Frage".

## Tests

- Test-driven for logic that matters (bookkeeping, tax calculation, filings, Fristen, payroll, money): the case first, from the kb document and the norm, then the code.
- Thought-out tests instead of many: one case per equivalence class with its source, a coverage matrix of the rule data; the suite fails when a rule has no case. No tests for trivia.
- Every audit finding becomes a case. A disagreement between a case catalog and the engine is settled at the source, never by adjusting the expected value to the code.
- Run the smallest level that proves the change (`scripts/test.sh check`, `affected`); the full gate (`scripts/gate.sh`, nextest `--profile full`) runs once per merge. The default nextest run leaves out the on-demand tier, server tests named `slow_...` (`.config/nextest.toml`). Report the summary lines. Which level when: skill `.claude/skills/testing`; cases: `.claude/skills/domain-tests`; `https://decuma.de/en/docs/developers/verification`.

## Conventions

- English prose in code, docs and commits; German terms for legal and tax concepts without a precise English equivalent (Voranmeldung, Vorsteuer, Kennzahl, Kontenrahmen, Gesellschafterbeschluss). The kb content itself is German.
- Money is a decimal type, never float.
- No em dashes in generated documents.
- Decisions are ADRs in `docs/adr/` (index in its README, open points in 0001); record a decision there before building on it.
