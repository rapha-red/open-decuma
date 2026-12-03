# ADR 0059: Enable Banking as an open provider of the consent port

Status: accepted (2026-12-02), built (#39): `decuma_ports::enable_banking::EnableBanking`, wired as `DECUMA_BANK_CONSENT=enable_banking` (https://decuma.de/en/docs/developers/ports-hooks, "Enable Banking"). The bank list `aspsps(country, psu_type?)` reaches the bank picker through the port method `banks` and the query `bank_connection.banks` (#42). Implements the consent port of ADR 0058.

## Context

An operator who runs the open code needs live bank reads without holding bank credentials (ADR 0011). Enable Banking is a licensed account-information service provider with a documented API (https://enablebanking.com/docs/api/reference/, retrieved 2026-12-02), hosted consent screens and coverage of German and other European banks. Other open bookkeeping software already ships an adapter for it; it is no secret worth keeping closed, and without it a self-hosting operator would have to write the adapter themselves.

## Decision

- The open code ships an Enable Banking provider of the consent port. The operator brings their own application: application id and the path of its private key file in the environment; requests are signed as JWT RS256 (`kid` = application id, `aud` `api.enablebanking.com`, at most 24 h).
- Account information only. The provider calls no payment endpoint; a test guards that no request path outside the account-information endpoints is built.
- `start` → `POST /auth` with `access.valid_until` = now + the ASPSP's `maximum_consent_validity` (from `GET /aspsps`, never more), `transactions_extended_history: true`; `complete` → `POST /sessions`; `status` → `GET /sessions/{id}`; `revoke` → `DELETE /sessions/{id}`.
- Statements: only `BOOK` lines; first sync `strategy=longest`, later `strategy=default` with `date_from`/`date_to`; paging until `continuation_key` is null (the key is valid only within the session). PSU headers only on a user-triggered sync, and then all the ASPSP requires or none.
- Mapping, generic for every bank: booking date falls back to value date, then transaction date; amount from the decimal string with the sign of `credit_debit_indicator`; counterparty is the debtor for a credit and the creditor for a debit; reference text from `remittance_information` (plus `reference_number`); `entry_reference` is the bank reference; an end-to-end reference is read from an `EREF+` tag when present; `transaction_id` is never a key. Closing balance `CLBD`, else `ITBD`, never a balance with pending amounts. Every field the reference marks optional may be missing.
- The bank picker lists what `GET /aspsps` returns for the countries of the application.

## Consequence

The provider is configured per installation, like the transmission port. An operator who needs extra steps around consent (for example an onboarding step of their provider account) wraps the provider through the consent port; the open provider stays the documented API only.
