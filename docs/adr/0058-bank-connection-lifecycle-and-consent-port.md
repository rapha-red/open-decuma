# ADR 0058: Bankzugang lifecycle and the consent port

Status: accepted (2026-12-02), built. Builds on ADR 0011 (bank ladder), 0027 (Bankkonto and bank import), 0030 (secrets at rest), 0051 (bank port), 0052 (classes of Commands). Provider: ADR 0059. Dedup: ADR 0060.

## Context

The bank port of ADR 0051 is per installation: one provider, no consent, no per-Mandant state. Live bank access through a licensed account-information provider needs a consent the account holder gives at the bank, valid for a limited time (usually 180 days), for one or many accounts, per Mandant, renewed by a new consent, with unattended daily reads.

## Decision

- **Bankzugang** (`bank_connection`): one row per consent and Mandant (row-level security as every Mandant table): provider, ASPSP name and country, PSU type (`business`, `personal`), state, `valid_until`, `renews`, hash and expiry of the callback state, lifecycle timestamps and `end_reason`, and sync health (`last_attempt_at`, `last_success_at`, `failure_count`, `next_attempt_at`, redacted `last_error`). A renewal is a new Bankzugang with `renews`, never an update in place, so every consent stays as evidence.
- **States**: `pending` → `active` → `expired` | `revoked` | `superseded`; `pending` → `failed`. "Expiring" is derived from `valid_until` (14 days), not stored. A transient sync error never changes the state; only the health fields. On a sync error the provider's session status decides: expired or closed → `expired`, revoked at the bank → `revoked`, everything else transient.
- **Sync position on the Bankkonto**, not on the Bankzugang: the last delivered day. A renewal continues where the Bankkonto stopped; dedup and the balance continuity of ADR 0027 make the overlap harmless.
- **Binding**: on completion each account the session offers is bound to a Bankkonto of the Mandant by the provider's stable account hash, with the IBAN as a check; a new Bankkonto is created when none matches. Only EUR accounts with an IBAN are bound (cards and loans never). One active Bankzugang per Bankkonto, as a database constraint. An IBAN mismatch for a known hash is refused, never rebound silently.
- **Consent port** `BankConsent`, next to the unchanged `BankData`: `start(aspsp, psu_type, redirect, valid_until, state) -> url`, `complete(code) -> {session, accounts, valid_until}`, `accounts(session)`, `statement(session, account, range, psu_headers?)`, `status(session)`, `revoke(session)`. A provider can be wrapped (another implementation of the trait that delegates) to add steps before `start` or after `revoke`; that is the extension point, not a fork.
- **Commands**: `bank_connection.start {aspsp_name, aspsp_country, psu_type, renews?}`, `bank_connection.complete {state, code | error}` (the callback; only for a logged-in Account with the right to manage the Mandant the state is bound to; the state is single use and expires after 30 minutes), `bank_connection.list`, `bank_connection.sync {id}` (manual, with the caller's PSU headers, at most every 5 minutes), `bank_connection.revoke {id}` (state first, then provider; history stays). None is in the money class; none books. An agent may start, list and sync; revoke is not allowed to an agent by the default policy (policy data).
- **Loading**: the first sync reads all history the provider gives; later syncs and renewals read from 7 days before the last delivered day to today. Bankumsätze before the bookkeeping start (the first day of the Mandant's first period in the installation, or the Bankkonto's opening-balance date when later) are stored for reference and open no Vorgang. Every statement goes through `bank_transaction.deliver`.
- **Scheduler**: one pure function `due(bankzugang, bankkonten, now) -> {sync?, range, next_attempt_at, reminder?}` with the clock injected: daily, a 20-hour guard on attempts (failed attempts count), backoff +1 h, +4 h, then the next day, a provider rate limit +6 h, reminders 14 and 7 days before `valid_until`, one notification after three failed days. A small in-process loop runs it for a self-hosted installation; any other runner calls the same function. Fetched Bankumsätze cause no notification and no approval.
- **Secrets**: the provider session id is stored in the secret store of ADR 0030 (kind `bank_session`, Mandant, kind and id as associated data, outside the export). Callback code, state, session ids and provider tokens never enter a Command payload, the Command-Log, Events, logs or error texts; the log records `sha256(code)`. Provider error bodies are reduced to code and status.

## Considered

- Consent as an update of one row per bank (as a competitor does): loses the earlier consent as evidence and needs the sync position copied between rows.
- Sync position on the Bankzugang: breaks when a Bankkonto moves to a renewed consent.
- Extending `BankData` with sessions: the per-installation HTTP provider has no consent; two traits keep each simple.

## Consequence

FinTS, which ADR 0011 placed in the self-hosted installation, is not built now; the ladder's file import and API delivery stay open in every tier.
