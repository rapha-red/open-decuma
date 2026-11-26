# SDK for harness builders

OpenDecuma is the application layer; a harness is a program that works on it: a bookkeeping script, an integration, an agent loop around a model. It reaches the instance through the same Commands and queries as the web app, with an API-Schlüssel, and through nothing else. The SDKs in `sdk/` (Python, TypeScript, Rust; Apache-2.0, ADR 0033) are that access in three languages. Everything here is the same in all three; names follow the language (`from_env`, `fromEnv`, `from_env`).

## Install

From a checkout (the SDKs are not on a package index yet):

| Language | Install | First call |
|---|---|---|
| Python 3.11+ | `pip install ./sdk/python` (no dependency) | `Decuma.from_env().journal_liste({"pro_seite": 5})` |
| TypeScript, Node 22.18+ | `(cd sdk/typescript && npm ci)` builds `dist/`, then `npm install <checkout>/sdk/typescript` | `await Decuma.fromEnv().query('journal.liste', { pro_seite: 5 })` |
| Rust | `decuma-sdk = { path = "<checkout>/sdk/rust" }` | `Client::from_env()?.journal_liste(&abfrage).await?` |

The examples in `sdk/*/examples/` run from the checkout without installing. A local instance to call: `decuma dev --seed muster-gmbh` prints `address` and `api-key` (README, "Build on it").

## Connect

| What | Python | TypeScript | Rust |
|---|---|---|---|
| Client | `Decuma(url, token=, mandant=, sprache=, timeout=)` | `new Decuma(url, {token, mandant, sprache, timeout})` | `Client::new(url).token(..).mandant(..).sprache(..).timeout(..)` |
| From the environment | `Decuma.from_env()` | `Decuma.fromEnv()` | `Client::from_env()` |
| Sign a person in | `d.anmelden(email, passwort, code=None)` | `await d.anmelden(email, passwort, code?)` | `client.anmelden(email, passwort, code).await?` |

`from_env` reads `DECUMA_URL` (default `http://127.0.0.1:8080`) and `DECUMA_API_KEY`, as the CLI does.

Two kinds of credential, both sent as `Authorization: Bearer`:

- **API-Schlüssel**: for a harness. Bound to one Mandant (no `Decuma-Mandant`), limited to the Freigabeklassen it was created with (without any it only reads: queries and exports, no other Command; ADR 0047), never able to do what is for a human only. A person creates it (`api_schluessel.anlegen`, second factor required) and sees the secret once.
- **Session**: for a person. `anmelden` keeps the token; a session works on every Mandant of the person, so set `mandant` (`Decuma-Mandant`) before a Mandant call. Use a session to set a harness up (create the key, set the Freigaberichtlinie), not to run it.

`sprache` (`de` or `en`) chooses the language of `detail`, `next_step` and warning texts.

## Commands, queries, types

Every change is a Command, every read a query; both are called by their name, or through a generated method (`buchung_buchen`, `befehl_pruefen`) in Python and Rust. Payloads and results are typed from the OpenAPI document: TypedDicts in Python, structs in Rust, `openapi-typescript` types in TypeScript. Money is a decimal string (`"119.00"`), never a float; in Python results parse to `Decimal`, in Rust to `rust_decimal::Decimal`.

Every schema of the document has an explicit, stable name (`BefehlPruefung`, `JournalGebucht`, `ListeEreigniszeile`; a test refuses a name the generator would number). On top, per operation: `<Operation>Payload` and `<Operation>Output` in Python and Rust (`BefehlPruefenPayload`, `BefehlPruefenOutput`), and `CommandPayload<'name'>`, `CommandResult<'name'>`, `QueryPayload<'name'>`, `QueryResult<'name'>` in TypeScript. Where every field of a payload is optional it may be left out.

Options of a Command call: `begruendung` (why; stored in the Command-Log) and `idempotency_key` (`idempotencyKey` in TypeScript, `Opts` in Rust).

## Tools: what may I call, would this call work

- `zugang.werkzeuge` (query): the Commands and queries this credential can use on its Mandant, filtered like `zugang.befehle`, and the installation's reference queries (`kategorie.liste`, `steuerschluessel.gueltig`, `ereignis.typen`, `formulardefinition.lesen`, ...), which MCP offers as tools too. Per tool: `name`, `art` (command or query), `beschreibung`, `payload_schema` and `output_schema` (JSON Schema 2020-12, inlined, so a model can be given them as they are), `freigabeklasse`, `nur_mensch` (a human only), `idempotent`, `begruendung_pflicht`. Names contain a dot; a model API that allows no dot in tool names needs a name map on your side.
- `befehl.pruefen` (query): a dry run of one Command with a payload and Begründung. It runs the checks of execution before the handler (payload shape, "human only", second factor, Freigaberichtlinie, Begründung) and answers `ergebnis`:
  - `ausfuehrbar`: it would execute now, without anyone's confirmation.
  - `braucht_menschen`: a human must give or confirm it (`code` `needs_human`).
  - `abgelehnt`: refused, with `code`, `detail` and `next_step`.

  Nothing changes, nothing is logged. The handler's own refusals (a closed period, a missing Beleg) show only on execution, so execute with the same error handling.

A Command marked `RUN_BY` other than `Anyone` is no tool of a program: `Person` (the year lock and its Berichtigung, ADR 0042: the handler answers `needs_human` to any program) and `Installation` (the installation's own consumers, such as `vorgang.kategorie_vorschlagen`). They are left out of `zugang.befehle`, `zugang.werkzeuge` and MCP `tools/list` for programs; `befehl.pruefen` answers `braucht_menschen` for a `Person` Command.

## What needs attention

`attention.list` (query) answers "what do I do next" for the Mandant in one call, most urgent first (dated items by their day, overdue ones first; then the queues and the Hinweise). Per item: `kind` (`release`, `filing`, `frist`, `year_end`, `question`, `beleg`, `bank_transaction`, `notice`), `text`, `reference` (the Meldung, the year, the code of a Hinweis), `due_on`, `overdue`, `amount`, `count` (a queue), `source` (where a Hinweis comes from), `next_command` with `next_payload` where the item knows it, `needs_person` (why only a person takes the step, e.g. the Freigabe) and the app's `href`. Items also carry `frist`, `state` and `step` for Meldungen. A loop reads it, calls `next_command`, and stops when only `needs_person` items and notices remain. `horizon_days` (default 30, up to 400) sets how far ahead a Frist that cannot be acted on yet is listed (kind `frist`). Each source runs only when the caller may run its query directly, so a team member without "Sieht Lohn" gets no payroll item (ADR 0050).

Parity: everything the web app does is a tool for a key with the Freigabeklasse it needs, except what is a person's by design (the person's own Account and sessions, credentials and rights, the Freigabe of a filing bound to its hash). The guard test `every_operation_of_the_app_is_open_to_an_api_schluessel_or_human_by_design` (crates/decuma-server/tests/surfaces.rs) holds that list with a reason per entry and fails when the app uses anything else a key cannot. `scripts/agent-month.py` works one month of a GmbH over MCP only against `decuma dev`.

## Errors

A refusal is a `Problem`: `status`, `code` (a string, so a code of a later instance still arrives), `detail`, `next_step` (both in `sprache`), `needs_human`, and the whole body (`body`). Nothing was executed.

| `code` | `status` | What a harness does |
|---|---|---|
| `validation` | 422 | Read `detail` and `next_step`, correct the payload, propose again |
| `not_authenticated` | 401 | The key is missing, revoked or expired: stop, a person creates a new one |
| `not_allowed` | 403 | The credential may not do this: stop or choose another way |
| `needs_human` | 403 | A human must decide: **stop and hand over**; do not retry, do not look for a way around |
| `second_factor_required` | 403 | A person must set up or give the second factor |
| `unknown_command`, `not_found` | 404 | Wrong name or id: list the tools again |
| `conflict` | 409 | The state does not allow it; `next_step` says what to do first |
| `idempotency_conflict` | 409 | The same key was used with another payload: use a new key for new work |
| `internal` | 500 | Retry later with the same idempotency key |

A network failure is not a `Problem`: it is the language's own error (`URLError`, a rejected `fetch`, `Error::Transport`). Calls time out after 30 seconds by default (`timeout`). The SDKs do not retry by themselves; retry a Command only with an idempotency key.

## Idempotency

`idempotency_key` makes a Command safe to repeat. The same key with the same payload returns the first result unchanged and runs nothing; the result then carries the warning `dublette`. The same key with another payload is `idempotency_conflict`. Derive the key from the work (a Beleg hash, a bank transaction id), not from the attempt, so that a restarted harness repeats the key.

## Begründung

Every Command an Agent issues needs a non-empty Begründung (`validation` otherwise); the MCP server requires it of every tool. With an API-Schlüssel over REST it is optional, but send it: it is stored with the Command in the Command-Log (GoBD evidence of who did what and why) and shows in `verlauf.liste`.

## Lists

Every list query takes the same `Listenabfrage` (`text`, `von`, `bis`, `filter`, `sortierung`, `seite`, `pro_seite` up to 500, `format`) and answers one page: `zeilen`, `gesamt` (after the filters), `alle`, `seite`, `pro_seite`. To read all rows of a list use the iterator, which asks page after page:

- Python: `for zeile in d.zeilen("journal.liste", {"filter": {...}})`
- TypeScript: `for await (const zeile of d.zeilen('journal.liste', {...}))`
- Rust: `let rows: Vec<types::Buchung> = client.zeilen("journal.liste", &abfrage).await?`

The `format` values `csv`, `xlsx` and `pdf` return the file in `datei` (`dateiname`, `medientyp`, `inhalt`) for one query as it is, not per page.

## Files

`hochladen_pfad(pfad)` (`hochladenPfad`, `hochladen_pfad`) stores one file unchanged in the Belegablage and returns its SHA-256 `hash`. The media type follows the extension (`.pdf`, `.jpg`, `.png`, `.webp`, `.heic`, `.xml`) unless passed; the instance checks that the content is what it claims. `hochladen(bytes, medientyp)` is the same for bytes in memory. Then `beleg.einliefern {seiten: [hash, ...]}` turns the stored pages into a Beleg, and `datei(hash)` returns a stored file or an export (the `download_url` of `mandant.exportieren` ends in its reference).

## Events and webhooks

Every change leaves Events in the outbox. `ereignis.typen` lists the types with their fields, `ereignis.liste` the Events of the Mandant with the state of their deliveries. A harness that is reachable by URL subscribes with `webhook.anlegen {url, ereignisse: [typ]}`; the signing secret is shown once.

A delivery is `POST <url>` with the body `{id, typ, at, daten}` and the header `Decuma-Signatur: t=<unix seconds>,v1=<hex HMAC-SHA256(secret, "<t>.<body>")>`. Check it with the SDK on the raw bytes you received, before parsing anything else:

- Python: `ereignis = webhook_pruefen(geheimnis, header, body)` raises `ValueError`
- TypeScript: `const ereignis = await webhookPruefen(geheimnis, header, body)` rejects
- Rust: `webhook_pruefen(geheimnis, header, body, jetzt)` returns `Err(WebhookFehler)`

A wrong signature, a changed body and a delivery more than five minutes old (replay) are refused. The result is the Event; `typ` stays a string, so an Event type a later version adds, such as the usage report of a reading provider (`lesung.verbrauch`), arrives like any other: route on `typ`, ignore what you do not know. Answer with a 2xx within 10 seconds; a failed delivery is retried with a growing delay and a webhook that fails three times in a row is paused (`webhook.pausiert`). Delivery is at least once: deduplicate on `id`.

### Polling instead of webhooks

A harness behind a firewall has no URL to subscribe with. It pulls the same Events with the query `ereignis.holen {nach, typen, anzahl}`: the Events of its Mandant after the cursor `nach`, oldest first, each with the body a webhook receives (`{id, typ, at, daten}`), at most `anzahl` (1 to 500, default 100). The answer is `{ereignisse, cursor, mehr}`: keep `cursor` and pass it as `nach` next time (store it, so a restart goes on where it stopped); `mehr` says more are waiting, so call again at once instead of sleeping. `typen` narrows the types (from `ereignis.typen`); the cursor still moves past the other types. Delivery is at least once: a harness that stops between handling an Event and storing the cursor sees it again, so deduplicate on `id`.

Python:

```python
cursor = gespeichert() or 0
while True:
    antwort = d.ereignis_holen({"nach": cursor, "typen": ["buchung.gebucht"]})
    for e in antwort["ereignisse"]:
        verarbeiten(e)                      # route on e["typ"]; dedupe on e["id"]
    cursor = antwort["cursor"]
    speichern(cursor)
    if not antwort["mehr"]:
        time.sleep(30)
```

TypeScript:

```ts
let cursor = gespeichert() ?? 0
for (;;) {
  const antwort = await d.query('ereignis.holen', { nach: cursor, typen: ['buchung.gebucht'] })
  for (const e of antwort.ereignisse) await verarbeiten(e)
  cursor = antwort.cursor
  speichern(cursor)
  if (!antwort.mehr) await new Promise((r) => setTimeout(r, 30_000))
}
```

Rust:

```rust
let mut cursor = gespeichert().unwrap_or(0);
loop {
    let antwort = client
        .ereignis_holen(&types::EreignisHolenPayload { nach: Some(cursor), typen: Some(vec!["buchung.gebucht".into()]), anzahl: None })
        .await?;
    for e in &antwort.ereignisse {
        verarbeiten(e).await?;
    }
    cursor = antwort.cursor;
    speichern(cursor)?;
    if !antwort.mehr {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    }
}
```

`sdk/python/examples/ereignisse.py` runs this loop against `decuma dev --seed muster-gmbh` (part of `scripts/sdk.sh test`). `ereignis.liste` is the list for people (with the state of webhook deliveries, newest first); a program reads `ereignis.holen`.

## The agent loop

`sdk/python/examples/agent.py`, `sdk/typescript/examples/agent.ts` and `sdk/rust/examples/agent.rs` are one loop in three languages, against `decuma dev --seed muster-gmbh`:

1. The Inhaber (a person, signed in) lets the API-Schlüssel of the seed book alone up to 1000.00 (`freigaberichtlinie.zelle_setzen`).
2. The harness, with the key only, lists its tools (`zugang.werkzeuge`).
3. For each proposal (a fixed list here; a model in a real harness) it dry-runs the Command (`befehl.pruefen`): `abgelehnt` is reported with `code`, `detail` and `next_step` so the proposer can correct it; `ausfuehrbar` is executed with a Begründung and an idempotency key; `braucht_menschen` stops the loop and hands over.
4. It checks the result in the Journal, not in the answer it was given.

```sh
cargo build -p decuma-server --bin decuma
DECUMA_DEV_POSTGRES_URL=postgres://... target/debug/decuma dev --seed muster-gmbh   # prints address and api-key
DECUMA_URL=http://127.0.0.1:<port> DECUMA_API_KEY=<api-key> python3 sdk/python/examples/agent.py
```

`scripts/sdk.sh test` starts the instance, passes the printed address and key, and runs the three examples; each asserts its own outcomes (one refused proposal, one executed, one stop at `needs_human`, one Buchung in the Journal even after a second run) and exits non-zero otherwise.

What the loop leaves to you: where proposals come from, how a tool result and a `Problem` are shown to the model, how long a human may take. Those are the harness; the application layer only guarantees that nothing a harness does bypasses the Freigaberichtlinie, the Begründung, the idempotency or the log.
