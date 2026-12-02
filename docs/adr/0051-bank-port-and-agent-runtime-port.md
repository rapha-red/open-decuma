# ADR 0051: Bank port and agent-runtime port

Status: accepted (2026-11-26). Builds the two ports ADR 0008 names that had no trait yet (#39), on top of the bank import (ADR 0027) and the agent harness surface (ADR 0044). Number 0051: 0049 and 0050 were taken by parallel work.

## Bank port

- **Trait** `decuma_ports::bank::BankData` with typed records: `accounts()` gives `BankAccountInfo {iban, name?, currency}`; `statement(iban, from, to)` gives `BankStatement {currency, opening_balance, closing_balance, transactions}`, each `BankTransaction {booking_date, value_date?, amount, name?, iban?, reference_text?, bank_reference?, end_to_end_reference?}` (credit positive). Registered as the service `Bank`.
- **No rule of its own.** `bank_transaction.fetch {bank_account_id, first_day, last_day}` asks the port for the Bankkonto's IBAN and hands the statement to the handler of `bank_transaction.deliver`: the same Beleg (the delivery as JSON, Kanal `api`, format `api`), known-line skipping, balance continuity and Rückfragen. A statement in another currency than EUR is refused before anything is stored, as for files. A provider that fails is `conflict` with the way by file as next step; without a provider `not_allowed` with the same next step. `bank_connection.accounts` lists the accounts the connection offers. The port never books.
- **Providers.** The generic HTTP provider (`DECUMA_BANK=http`, `DECUMA_BANK_URL`, optional `DECUMA_BANK_API_KEY`) speaks a documented JSON contract (`GET {url}/accounts`, `GET {url}/accounts/{iban}/statement?from=&to=`, https://decuma.de/en/docs/developers/ports-hooks) to a service the operator runs in front of their bank; the fake (`DECUMA_BANK=fake` under `decuma dev`, `PUT /dev/bank`; `App::mit_bank_fake` in tests). No bank protocol (FinTS, PSD2 aggregators) is built in; those are their own tickets and would plug in behind the same trait.

## Agent-runtime port

- **Trait** `decuma_ports::runtime::AgentRuntime::on_event(event, toolbox)`: the installation hands a runtime each Event of a Mandant (`RuntimeEvent`, the webhook body with the Mandant) together with a `Toolbox` bound to the runtime's Agent on that Mandant. The toolbox is the only way back in: `tools()` (`access.tools`), `query`, `check` (`command.check`, a `Verdict`: executable, needs human, refused) and `execute` (an `Outcome`: executed with its output, needs human, refused). A `ToolCall` carries the Command, its payload, the Begründung and an optional idempotency key.
- **Wiring** in `decuma_commands::runtime`: `AgentToolbox` issues every call through the `Executor` as `Actor::Agent`, so admission, the Freigaberichtlinie, a queued confirmation, the Begründung and the Command-Log apply exactly as over REST or MCP; the Agent acts for an Account (`on_behalf_of`) and holds exactly its rights on the Mandant, "Sieht Lohn" included, and none of payroll without one (2026-12, https://decuma.de/en/docs/developers/ports-hooks); `RuntimeConsumer` is an outbox consumer (at least once, in order per Mandant) that hands Events to a registered runtime. The open build registers no runtime and ships none: no loop policy, no prompts, no model. The fake (`AgentRuntimeFake`) dry-runs and executes a scripted list of calls for tests.
- **Out of process** a runtime needs no port: webhooks or `event.poll` plus the SDK give the same toolbox over the wire (https://decuma.de/en/docs/developers/sdks, "The agent loop"). So this port has no HTTP provider, unlike ADR 0008's general rule.

## Consequences

- A runtime sees the Events its own Commands cause; avoiding loops is the runtime's concern.
- The contracts are a stable surface: changing a field is a breaking change of this repository.

Considered: the bank port writing Bankumsätze itself (a second import path with its own checks); a statement type in the buchhaltung crate (the port crate would depend on the ledger); a runtime port returning proposals for the installation to execute (the runtime could not read or dry-run between steps, and the execution order would become the installation's policy).
