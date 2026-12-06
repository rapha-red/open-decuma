# ADRs

One decision per file, `NNNN-slug.md`, numbered in order. Format: a title, a status line, then context, decision and reason in a few sentences; "Considered" and "Consequence" only where they add something. An ADR is written when a decision is hard to reverse, surprising without context, and the result of a real trade-off. An ADR is never rewritten; a later ADR supersedes it.

| No. | Title | Status |
|---|---|---|
| 0001 | [Open decisions](0001-open-decisions.md) | open |
| 0002 | [Licences: AGPL-3.0 with CLA, Apache-2.0 for SDKs, kb unpublished](0002-licence.md) | accepted |
| 0003 | [Rust and PostgreSQL in every tier](0003-rust-postgresql.md) | accepted |
| 0004 | [Greenfield; other projects are references](0004-greenfield.md) | accepted |
| 0005 | [Every state change is a typed command from one registry](0005-command-layer.md) | accepted |
| 0006 | [Immutable double-entry journal; filings are computed from it](0006-immutable-journal.md) | accepted |
| 0007 | [One database, shared schema, row-level security per Mandant](0007-row-level-security.md) | accepted |
| 0008 | [Ports are Rust traits with HTTP providers; no plugin system](0008-ports.md) | accepted; model providers superseded by 0049 |
| 0009 | [Transmission port; release bound to a hash; ERiC in its own process](0009-transmission.md) | accepted |
| 0010 | [One rule mechanism for Kontierung, automation and approval policy](0010-rule-mechanism.md) | accepted |
| 0011 | [Bank ladder; no bank credentials on a server run for others](0011-bank-access.md) | accepted |
| 0012 | [Svelte single-page app served from the binary](0012-frontend.md) | accepted |
| 0013 | [Tax rules are versioned data with a primary source; quality is enforced in the pipeline](0013-rule-data-and-verification.md) | accepted |
| 0014 | [E-mail: a receiver inside the binary, sending through plain SMTP](0014-email.md) | accepted |
| 0015 | [Filing without the official library is first-class; capabilities that depend on a grant sit behind feature flags](0015-portal-ways-and-feature-flags.md) | accepted |
| 0016 | [Foundation stack, database roles and local instances](0016-foundation-stack.md) | accepted |
| 0017 | [Mechanics of the command layer](0017-command-layer-mechanics.md) | accepted |
| 0018 | [REST, CLI and MCP generated from the registry; feature flags from the environment](0018-generated-surfaces.md) | accepted |
| 0019 | [Belegablage on object_store; Regelwerk as embedded TOML files](0019-belegablage-and-regelwerk.md) | accepted |
| 0020 | [Accounts, sessions, API-Schlüssel and the Freigaberichtlinie](0020-accounts-mandant-access.md) | accepted |
| 0021 | [Every refusal names the next step; results carry warnings](0021-refusals-and-warnings.md) | accepted |
| 0022 | [A build with more crates reuses the binary through one trait](0022-builds-with-more-crates.md) | accepted |
| 0023 | [Backend of the web app: languages, mail, links by e-mail, browser session, lists, export, embedded app](0023-app-backend.md) | accepted |
| 0024 | [Books 1: Eingang, capture and Journal](0024-books-1.md) | accepted |
| 0025 | [Filing 1: Meldung engine, Freigabe bound to the hash, Übermittlung through a port](0025-filing-engine.md) | accepted |
| 0026 | [Fristen computed on read from rule data and master data](0026-fristen.md) | accepted |
| 0027 | [Books 2: Bankkonto and bank import](0027-books-2-bank-import.md) | accepted |
| 0028 | [Books 2: Offene Posten, payments, Abgleich, Istversteuerung, Kleinunternehmer](0028-books-2-abgleich.md) | accepted |
| 0032 | [Reports 1: Auswertungen from the Journal, Gliederung as rule data, exports from CSV](0032-reports-1.md) | accepted |
| 0029 | [Books 3: Einnahmen (Geschäftspartner, Rechnungen, Angebote, series, Mahnungen)](0029-books-3-einnahmen.md) | accepted |
| 0030 | [Work 1: Zugriffe, Regel engine, webhooks, e-mail receiver, notifications](0030-work-1.md) | accepted |
| 0031 | [Books 4: foreign currency, differences at payment, invoice check, E-Rechnung reading, Skonto, Anzahlung, Forderungsausfall, Bewirtung, Einfuhrumsatzsteuer, Kassenbuch](0031-books-4-ausgaben.md) | accepted |
| 0034 | [Filing 2: Zusammenfassende Meldung by hand, portal upload files](0034-filing-2-zusammenfassende-meldung.md) | accepted |
| 0033 | [SDKs: a hand-written core per language, types and methods generated from the OpenAPI document](0033-sdks.md) | accepted |
| 0035 | [Migration 1: Umstieg from another program, DATEV-Format, data for the tax audit](0035-migration-1-umstieg.md) | accepted |
| 0036 | [Self-hosting setup, first access without SMTP, second factor for critical actions](0036-self-hosting-setup-and-first-access.md) | accepted |
| 0037 | [A Meldung whose values come from records other than Buchungen](0037-meldung-from-records.md) | accepted |
| 0038 | [Domain test kit: case files, invariants, coverage of the rule data](0038-domain-test-kit.md) | accepted |
| 0039 | [Trust: no verification state in user-facing text; gate rule](0039-trust-no-verification-state-in-user-text.md) | accepted |
| 0040 | [Lohn 1: payroll engines as pure functions over versioned rule data, the payroll month as a run of Abrechnungen](0040-lohn-1.md) | accepted |
| 0041 | [Work 1b: Rücknahme of a Regel](0041-work-1b-ruecknahme.md) | accepted |
| 0042 | [Year-end 1: Anlagenverzeichnis, closing entries, Jahresabschluss, year lock](0042-year-end-1.md) | accepted |
| 0043 | [Year-end 2: yearly returns from the Journal](0043-year-end-2.md) | accepted |
| 0044 | [Agent harness surface: tool catalogue, dry run, Begründung on agent writes](0044-agent-harness-surface.md) | accepted |
| 0045 | [Model ports: decision port, usage report, generic chat-completions provider](0045-model-ports-and-chat-completions-provider.md) | accepted; provider superseded by 0049 |
| 0046 | [Remote MCP over Streamable HTTP and OAuth for connected apps](0046-remote-mcp-and-oauth.md) | accepted |
| 0047 | [An API-Schlüssel without Freigabeklassen only reads](0047-read-only-api-schluessel.md) | accepted |
| 0048 | [English public names](0048-english-public-names.md) | accepted |
| 0049 | [Ports and hooks, no built-in AI features](0049-ports-and-hooks-no-built-in-ai-features.md) | accepted |
| 0050 | [What needs attention in one query; Commands no program runs](0050-attention-list-and-run-by.md) | accepted |
| 0051 | [Bank port and agent-runtime port](0051-bank-port-and-agent-runtime-port.md) | accepted |
| 0052 | [Every write Command has a Freigabeklasse; administration is one](0052-every-write-has-a-freigabeklasse.md) | accepted |
| 0053 | [Guided capture, preparation and the quality gate of pictures](0053-capture-preparation-and-quality-gate.md) | accepted |
| 0054 | [A limit is asked apart from access, and a replay passes it](0054-limits-apart-from-access.md) | accepted |
| 0055 | [Transmission through ERiC with the Mandant's own certificate](0055-eric-own-certificate.md) | accepted |
| 0056 | [A batch is many Commands, not one; automatic approval as data](0056-batch-and-automatic-approval.md) | part 1 accepted; part 2 proposed |
| 0057 | [Model ports are asked between two runs of a handler](0057-ports-are-asked-between-two-runs.md) | proposed |
| 0058 | [Bankzugang lifecycle and the consent port](0058-bank-connection-lifecycle-and-consent-port.md) | accepted, partly built |
| 0059 | [Enable Banking as an open provider of the consent port](0059-enable-banking-provider.md) | accepted, built |
| 0060 | [Dedup hardening for fetched and imported Bankumsätze](0060-bank-dedup-hardening.md) | accepted |
| 0061 | [Delegated decisions and the standing approval of the Voranmeldung](0061-delegated-decisions.md) | accepted, built |
| 0062 | [Automatic booking from a confidence](0062-automatic-booking-from-a-confidence.md) | accepted, built |
| 0063 | [Two more places for an extension: the Startseite's field and the navigation](0063-extension-places-startseite-and-navigation.md) | accepted, built |
