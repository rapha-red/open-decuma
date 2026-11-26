# Plugging in your own provider

OpenDecuma ships the ports as traits with typed request and result schemas, deterministic fakes for tests and `decuma dev`, and the SDKs; the provider behind a port is yours. A provider is registered on the installation before it serves (ADR 0008: composition at compile time, no plugin loading):

```rust
// After decuma_server::App::open(..), before decuma_server::serve(..):
let services = (*app.exec.services).clone().with(/* the service of the port */);
app.exec.services = std::sync::Arc::new(services);
```

## The bank port

`decuma_ports::bank::BankData` (ADR 0051), registered as `Bank(Arc<dyn BankData>)`:

| Method | Answer |
|---|---|
| `accounts()` | `Vec<BankAccountInfo>`: `{iban, name?, currency}` |
| `statement(iban, from, to)` | `BankStatement`: `{currency, opening_balance: {date, amount}, closing_balance: {date, amount}, transactions: [BankTransaction]}`, the booked lines from `from` to `to` (inclusive); `BankTransaction` = `{booking_date, value_date?, amount, name?, iban?, reference_text?, bank_reference?, end_to_end_reference?}`, `amount` credit positive with at most two decimals, `name` and `iban` of the other side |

`bank_transaction.fetch {bank_account_id, first_day, last_day}` asks the port and hands the statement to `bank_transaction.deliver`: it is kept as a Beleg, known lines are skipped, and the opening balance must continue the lines held (docs/app-contract.md, "Books 2: bank import"). A statement in another currency than EUR is refused; the port never books. `bank_connection.accounts` lists what `accounts()` gives.

**Without Rust: the HTTP provider.** `DECUMA_BANK=http` with `DECUMA_BANK_URL` (and optionally `DECUMA_BANK_API_KEY`, sent as `Authorization: Bearer`) asks a service you run in front of your bank:

- `GET {DECUMA_BANK_URL}/accounts` answers `{"accounts": [BankAccountInfo]}`.
- `GET {DECUMA_BANK_URL}/accounts/{iban}/statement?from=YYYY-MM-DD&to=YYYY-MM-DD` answers one `BankStatement`.

Field names as above; dates `YYYY-MM-DD`, amounts as decimal strings (`"-19.50"`); unknown fields are ignored. Any status other than 2xx is a failure, refused with `conflict` and the file import as next step. For example:

```json
{
  "currency": "EUR",
  "opening_balance": { "date": "2026-01-15", "amount": "10000.00" },
  "closing_balance": { "date": "2026-01-16", "amount": "10750.00" },
  "transactions": [
    { "booking_date": "2026-01-15", "amount": "800.00", "name": "Beispiel AG", "reference_text": "Rechnung 1", "bank_reference": "R1" },
    { "booking_date": "2026-01-16", "amount": "-50.00", "reference_text": "Kontoführung", "bank_reference": "R2" }
  ]
}
```

Under `decuma dev`, `DECUMA_BANK=fake` offers what `PUT /dev/bank` with `{account: BankAccountInfo, statement?: BankStatement}` set; in tests `App::mit_bank_fake()`.

## The agent-runtime port

`decuma_ports::runtime::AgentRuntime` (ADR 0051) is for a runtime that runs in the same process. The installation calls `on_event(event, toolbox)` for each Event of a Mandant (`RuntimeEvent {mandant_id, id, type, data, at}`, the body a webhook receives), at least once and in order. The `Toolbox` is bound to the runtime's Agent on that Mandant and is its only way in:

| Method | What it is |
|---|---|
| `tools()` | the tool catalogue (`access.tools`): name, kind, schemas, Freigabeklasse, marks |
| `query(name, payload)` | a query, read-only |
| `check(&ToolCall)` | the dry run (`command.check`): `Verdict::Executable`, `NeedsHuman(Refusal)` or `Refused(Refusal)`; nothing changes, nothing is logged |
| `execute(&ToolCall)` | the Command as the Agent: `Outcome::Executed {output}`, `NeedsHuman(Refusal)` (a confirmation is queued where the Command allows) or `Refused(Refusal)` |

`ToolCall` = `{command, payload, rationale, idempotency_key?}`; `rationale` is the Begründung stored in the Verlauf, and a Command without one is refused. `Refusal` = `{code, detail, next_step?}`. Every call passes the Freigaberichtlinie of the Agent and lands in the Command-Log like a call over REST or MCP.

Register it as an outbox consumer:

```rust
use decuma_commands::runtime::RuntimeConsumer;

let consumer = RuntimeConsumer { name: "my_runtime", exec: app.exec.clone(), runtime: Arc::new(MyRuntime), agent: MY_AGENT_ID };
// pass Arc::new(consumer) with the other consumers to decuma_commands::outbox::Dispatcher::new(..)
```

What the runtime does with an Event (which Events it acts on, how it plans, which model it asks, how it avoids reacting to the Events its own Commands cause) is yours; the open build ships no runtime. Test against `AgentRuntimeFake`, which dry-runs and executes a scripted list of calls on the first Event of a type and keeps every verdict and outcome.

Out of process a runtime needs no port: the same tools are reachable over the wire with an API-Schlüssel, Events by webhook or `event.poll` (docs/sdk.md, "The agent loop").
