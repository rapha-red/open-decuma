---
title: SDKs
description: "Die SDKs für Python, TypeScript und Rust: verbinden, Commands und Queries aufrufen, Dry Run, Fehler, Idempotenz, Listen, Dateien, Events und der Agent-Loop."
---

OpenDecuma ist die Anwendungsschicht; ein Harness ist ein Programm, das darauf arbeitet: ein Buchhaltungsskript, eine Integration, ein Agent-Loop um ein Modell. Es erreicht die Instanz über dieselben Commands und Queries wie die Web-App, mit einem API-Schlüssel, und über nichts anderes. Die SDKs in `sdk/` (Python, TypeScript, Rust; Apache-2.0, ADR 0033) sind dieser Zugang in drei Sprachen. Alles hier ist in allen dreien gleich; die Namen folgen der Sprache (`from_env`, `fromEnv`, `from_env`).

## Installation

| Sprache | Installation | Erster Aufruf |
|---|---|---|
| Python 3.11+ | `pip install "git+https://github.com/rapha-red/open-decuma#subdirectory=sdk/python"` (keine Abhängigkeit) | `Decuma.from_env().journal_list({"per_page": 5})` |
| TypeScript, Node 22.18+ | aus einem Checkout: `(cd sdk/typescript && npm ci)`, dann `npm install <checkout>/sdk/typescript` | `await Decuma.fromEnv().query('journal.list', { pro_seite: 5 })` |
| Rust | in `Cargo.toml`: `decuma-sdk = { git = "https://github.com/rapha-red/open-decuma" }` | `Client::from_env()?.journal_list(&params).await?` |

Die SDKs werden aus dem Repository installiert; sie sind nicht auf PyPI, npm oder crates.io veröffentlicht. Aus einem lokalen Checkout stattdessen: `pip install ./sdk/python`, `decuma-sdk = { path = "<checkout>/sdk/rust" }`. (`scripts/release.sh` kann sie in die Registries veröffentlichen; es läuft noch nicht.)

## Versionierung

Die REST API unter `/v1`, die CLI, die MCP-Tools und die SDKs folgen [Semantic Versioning](https://semver.org): Innerhalb einer Major-Version wird ein Command, eine Query, ein Feld oder ein Fehler-`code` nur ergänzt, nie umbenannt oder entfernt, und ein neues optionales Feld ändert nie, was ein bestehender Aufruf tut. Eine inkompatible Änderung kommt mit einer neuen Major-Version (und `/v2` für die REST API); `CHANGELOG.md` listet jedes Release. Die drei SDKs tragen die Version des OpenAPI-Dokuments, aus dem sie erzeugt sind.

Die Beispiele in `sdk/*/examples/` laufen aus dem Checkout ohne Installation. Eine lokale Instanz zum Aufrufen: `decuma dev --seed muster-gmbh` gibt `address` und `api-key` aus ([Demo-Instanz](/docs/start/demo)).

## Verbinden

| Was | Python | TypeScript | Rust |
|---|---|---|---|
| Client | `Decuma(url, token=, mandant=, language=, timeout=)` | `new Decuma(url, {token, mandant, language, timeout})` | `Client::new(url).token(..).mandant(..).language(..).timeout(..)` |
| Aus der Umgebung | `Decuma.from_env()` | `Decuma.fromEnv()` | `Client::from_env()` |
| Eine Person anmelden | `d.sign_in(email, password, code=None)` | `await d.sign_in(email, password, code?)` | `client.sign_in(email, password, code).await?` |

`from_env` liest `DECUMA_URL` (Standard `http://127.0.0.1:8080`) und `DECUMA_API_KEY`, wie die CLI.

Zwei Arten von Zugangsdaten, beide gesendet als `Authorization: Bearer`:

- **API-Schlüssel**: für ein Harness. An einen Mandanten gebunden (kein `Decuma-Mandant`), beschränkt auf die Freigabeklassen, mit denen er angelegt wurde (ohne eine liest er nur: Queries und Exporte, kein anderer Command; ADR 0047), nie fähig zu dem, was nur einem Menschen zusteht. Eine Person legt ihn an (`api_key.create`, zweiter Faktor nötig) und sieht das Secret einmal.
- **Session**: für eine Person. `sign_in` behält das Token; eine Session wirkt auf jedem Mandanten der Person, also setz `mandant` (`Decuma-Mandant`) vor einem Aufruf an einen Mandanten. Nimm eine Session, um ein Harness einzurichten (den Schlüssel anlegen, die Freigaberichtlinie setzen), nicht, um es zu betreiben.

`language` (`de` oder `en`) wählt die Sprache von `detail`, `next_step` und den Warnungstexten.

## Commands, Queries, Typen

Jede Änderung ist ein Command, jedes Lesen eine Query; beide werden mit ihrem Namen aufgerufen, oder in Python und Rust über eine erzeugte Methode (`buchung_post`, `command_check`). Payloads und Ergebnisse sind aus dem OpenAPI-Dokument typisiert: TypedDicts in Python, Structs in Rust, `openapi-typescript`-Typen in TypeScript. Geld ist ein Dezimal-String (`"119.00"`), nie ein Float; in Python werden Ergebnisse zu `Decimal` geparst, in Rust zu `rust_decimal::Decimal`.

Jedes Schema des Dokuments hat einen ausdrücklichen, stabilen Namen (`BefehlPruefung`, `JournalGebucht`, `ListeEreigniszeile`; ein Test lehnt einen Namen ab, den der Generator nummerieren würde). Dazu pro Operation: `<Operation>Payload` und `<Operation>Output` in Python und Rust (`CommandCheckPayload`, `CommandCheckOutput`), und `CommandPayload<'name'>`, `CommandResult<'name'>`, `QueryPayload<'name'>`, `QueryResult<'name'>` in TypeScript. Wo jedes Feld eines Payloads optional ist, darf er fehlen.

Das Ergebnis eines Commands oder einer Query trägt `warnings` (`{code, text, next_command?}`), wenn es welche gibt; sie blockieren nie, und `next_command` nennt den Command, auf den der Text zeigt, in jeder Sprache gleich. In Rust gibt jede Methode `Outcome<T>` zurück (`value` und `warnings`).

Optionen eines Command-Aufrufs: `rationale` (warum; im Command-Log gespeichert), `idempotency_key` (`idempotencyKey` in TypeScript, `Opts` in Rust) und `origin` `{kind, id, display_name}`: woher der Aufruf über die Zugangsdaten hinaus kommt (eine Automatisierung, eine Integration), mit dem Eintrag gespeichert, im Verlauf als Untertitel des tatsächlichen Akteurs gezeigt und ein Filter von `history.list` (`origin_kind`, `origin_id`; [REST](/docs/entwickler/rest)).

## Tools: Was darf ich aufrufen, würde dieser Aufruf funktionieren

- `access.tools` (Query): die Commands und Queries, die diese Zugangsdaten auf ihrem Mandanten nutzen können, gefiltert wie `access.commands`, und die Referenz-Queries der Installation (`category.list`, `steuerschluessel.valid`, `event.types`, `form_definition.get`, ...), die MCP auch als Tools anbietet. Pro Tool: `name`, `art` (command oder query), `beschreibung`, `payload_schema` und `output_schema` (JSON Schema 2020-12, inline, sodass man sie einem Modell so geben kann), `freigabeklasse`, `nur_mensch` (nur ein Mensch), `idempotent`, `begruendung_pflicht`. Namen enthalten einen Punkt; eine Modell-API, die keinen Punkt in Tool-Namen erlaubt, braucht auf deiner Seite eine Namenszuordnung.
- `command.check` (Query): ein Dry Run eines Commands mit Payload und Begründung, und optional dem `origin`, mit dem er ausgeführt würde (geprüft, wie die Ausführung ihn prüft; die Freigaberichtlinie entscheidet damit, wie sie es dann täte). Er führt die Prüfungen der Ausführung vor dem Handler aus (Form des Payloads, „nur Mensch“, zweiter Faktor, Freigaberichtlinie, Begründung) und antwortet `ergebnis`:
  - `ausfuehrbar`: Er würde jetzt ausgeführt, ohne Bestätigung von jemandem.
  - `braucht_menschen`: Ein Mensch muss ihn geben oder bestätigen (`code` `needs_human`).
  - `abgelehnt`: abgelehnt, mit `code`, `detail` und `next_step`.

  Mit `idempotency_key`, dem Schlüssel, den der Aufruf tragen würde, wird eine Wiederholung als solche geprüft.

  Nichts ändert sich, nichts wird protokolliert. Die eigenen Ablehnungen des Handlers (ein geschlossener Zeitraum, ein fehlender Beleg) zeigen sich im Dry Run des Commands selbst (nächster Punkt).

- `dry_run: true` im Body jedes Commands (REST `{"payload": ..., "rationale": ..., "dry_run": true}`, das MCP-Argument `dry_run`, `--dry-run` in der CLI, `dryRun` / `dry_run` in den SDKs): zuerst die Prüfungen von `command.check`, dann, sofern keine davon ablehnt, der Handler des Commands in einer Transaktion, die immer zurückgerollt wird. Die Antwort ist eine `BefehlPruefung` wie oben (HTTP 200) mit `output`: was die Ausführung jetzt zurückgäbe, ihre `warnings` darin. Eine Ablehnung des Handlers (eine Buchung in einem gesperrten Jahr, ein geschlossenes Bankkonto) ist `abgelehnt` mit ihrem `code`, `detail` und `next_step`; wenn die Freigaberichtlinie eine Person fragt, läuft der Handler nicht, und die Antwort ist `braucht_menschen` mit dem Ort der Bestätigung, ohne `output`. Nichts bleibt: keine Zeile, kein Eintrag im Command-Log, kein Event oder Webhook, keine Bestätigung, kein Versuch; der Idempotenz-Schlüssel wird nicht verbraucht (ein schon benutzter Schlüssel antwortet sein erstes Ergebnis). Ports mit Wirkung nach außen handeln nicht: Mail wird angenommen und nicht gesendet, eine Übermittlung wird wie von Hand übergeben und nicht gesendet, und jeder andere Port oder Service, den der Dry Run nicht als sicher kennt (Lesen, Entscheiden, Hinweise, Bank, Bestätigung der USt-IdNr., Push), fehlt, sodass der Handler antwortet wie auf einer Installation ohne ihn. Ein Geheimnis, das der Handler erzeugt (ein Schlüssel, ein Link), wird als `[secret]` gezeigt: Es hat nie existiert. Fehlgeschlagene Anmeldungen bleiben gezählt; Commands ohne Anmeldung, Installations-Commands und nur lesende Commands wie `check.export` und `datev.export` (was sie zurückgeben, ist ihr Ergebnis) haben keinen Dry Run (`validation`). Eine Query nimmt kein `dry_run`.

- `command.basis` (Query): was in den eigenen Aufzeichnungen des Mandanten schon hinter einem vorgeschlagenen Command steht, mit `{command, payload}` wie bei `command.check`. Sie antwortet `{rule, precedent, bank_match}`, jedes null, wenn es keines gibt:
  - `rule` `{rule_id, name}`: eine aktive Regel, die genau diesen Command mit diesem Payload erzeugen würde (ihre Aktion, mit den eigenen Werten des Payloads gefüllt, ist der Payload, und ihre Bedingung gilt für sie).
  - `precedent` `{seq, time, buchung_id}` (nur `buchung.record`): die letzte Erfassung, die eine Person mit demselben Geschäftspartner (sonst Aussteller), denselben Kategorien und Steuersätzen gebucht oder bestätigt hat, nicht storniert; `seq` ist ihr Eintrag für `history.get`.
  - `bank_match` `{candidates, single_match, proposal_matches}` (nur `bank_transaction.assign`): die Zahl der Kandidaten, die der deterministische Abgleich für den Bankumsatz hat, der einzige Kandidat, wenn sein Betrag dem Bankumsatz gleich ist (was `bank_transaction.assign_matching` verknüpft), und ob der Vorschlag genau ihn verknüpft.

  Nur lesend, mit den Rechten der Ausführung des Commands: Einem Teammitglied wird abgelehnt, was seine Fähigkeiten nicht umfassen (ein Lohn-Command ohne „Sieht Lohn“ ist `not_allowed`), ein Payload, der eine Lohnzeile nennt, ist `not_found`, und ohne „Sieht Lohn“ ist keine Lohnzeile ein Präzedenzfall, ein Kandidat oder eine abdeckende Regel. Sie entscheidet nichts; was der Aufrufer mit der Antwort macht (vorschlagen, fragen, ausführen), ist seine eigene Policy.

Ein Command mit `RUN_BY` anders als `Anyone` ist kein Tool eines Programms: `Person` (die Jahressperre und ihre Berichtigung, ADR 0042: Der Handler antwortet jedem Programm `needs_human`) und `Installation` (die eigenen Consumer der Installation, wie `case.propose_category`). Sie fehlen für Programme in `access.commands`, `access.tools` und MCP `tools/list`; `command.check` antwortet `braucht_menschen` für einen `Person`-Command.

Ein Command mit der Markierung `BOOKS_BELEGE` (`Entry::books_belege` in der Registry) kann eine Erfassung oder Belege buchen: Sein Handler kann die Buchung einer Erfassung erreichen, eine Buchung von Hand mit Belegen, die Rate einer wiederkehrenden Ausgabe (ihr Vertrag ist der Beleg), die Buchung, die auf einen Wechselkurs gewartet hat, oder die Buchung eines offenen Vorgangs, auch über einen Command, den er als Regel ausführt; oder er macht ein Dokument zum Nachweis dessen, was später gebucht wird (`recurring_expense.create`). Eine Installation, die die Crates einbettet und der Policy einen eigenen Schritt hinzufügt (die Rechnung jedes Vorgangs prüfen, den ein Command bucht, bevor ein automatisierter Akteur ihn ausführt), liest diese Markierung, um zu wissen, welche Commands sie ansehen muss; ein Weg von einem nicht markierten Command zu einer solchen Buchung lässt die Tests dieses Repositorys fehlschlagen.

## Was Aufmerksamkeit braucht

`attention.list` (Query) beantwortet „was mache ich als Nächstes“ für den Mandanten in einem Aufruf, das Dringendste zuerst (datierte Punkte nach ihrem Tag, überfällige zuerst; dann die Warteschlangen und die Hinweise). Pro Punkt: `kind` (`release`, `filing`, `frist`, `year_end`, `question`, `beleg`, `bank_transaction`, `notice`), `text`, `reference` (die Meldung, das Jahr, der Code eines Hinweises), `due_on`, `overdue`, `amount`, `count` (eine Warteschlange), `source` (woher ein Hinweis kommt), `next_command` mit `next_payload`, wo der Punkt sie kennt, `needs_person` (true, wenn eine Person den Schritt geht oder beantwortet, etwa die Freigabe) mit `person_reason` und dem `href` der App. Punkte tragen für Meldungen auch `frist`, `state` und `step`. Ein Loop liest sie, ruft `next_command` auf und hört auf, wenn nur noch `needs_person`-Punkte und Hinweise bleiben. `horizon_days` (Standard 30, bis 400) legt fest, wie weit voraus eine Frist gelistet wird, für die noch nichts zu tun ist (Art `frist`). Jede Quelle läuft nur, wenn der Aufrufer ihre Query direkt ausführen darf, sodass ein Teammitglied ohne „Sieht Lohn“ keinen Lohnpunkt bekommt (ADR 0050).

Parität: Alles, was die Web-App tut, ist ein Tool für einen Schlüssel mit der Freigabeklasse, die es braucht, außer was bewusst einer Person gehört (das eigene Konto und die Sessions der Person, Zugangsdaten und Rechte, die Freigabe einer Meldung, gebunden an ihren Hash). Der Wächtertest `every_operation_of_the_app_is_open_to_an_api_schluessel_or_human_by_design` (crates/decuma-server/tests/surfaces.rs) hält diese Liste mit einem Grund pro Eintrag und schlägt fehl, wenn die App etwas anderes nutzt, das ein Schlüssel nicht kann. `scripts/agent-month.py` arbeitet einen Monat einer GmbH nur über MCP gegen `decuma dev` ab.

## Fehler

Eine Ablehnung ist ein `Problem`: `status`, `code` (ein String, sodass auch ein Code einer späteren Instanz ankommt), `detail`, `next_step` (beide in `language`), `needs_human`, und der ganze Body (`body`). Nichts wurde ausgeführt.

| `code` | `status` | Was ein Harness tut |
|---|---|---|
| `validation` | 422 | `detail` und `next_step` lesen, den Payload korrigieren, neu vorschlagen |
| `not_authenticated` | 401 | Der Schlüssel fehlt, ist widerrufen oder abgelaufen: aufhören, eine Person legt einen neuen an |
| `not_allowed` | 403 | Die Zugangsdaten dürfen das nicht: aufhören oder einen anderen Weg wählen |
| `needs_human` | 403 | Ein Mensch muss entscheiden: **aufhören und übergeben**; nicht wiederholen, keinen Weg drumherum suchen |
| `second_factor_required` | 403 | Eine Person muss den zweiten Faktor einrichten oder angeben |
| `unknown_command`, `not_found` | 404 | Falscher Name oder falsche ID: die Tools neu listen |
| `conflict` | 409 | Der Zustand erlaubt es nicht; `next_step` sagt, was zuerst zu tun ist |
| `idempotency_conflict` | 409 | Derselbe Schlüssel wurde mit einem anderen Payload benutzt: für neue Arbeit einen neuen Schlüssel nehmen |
| `busy` | 503 | Nichts wurde getan, ein anderer Command dieses Mandanten läuft: derselbe Aufruf noch einmal nach `Retry-After`, mit demselben Idempotenz-Schlüssel |
| `internal` | 500 | Später mit demselben Idempotenz-Schlüssel wiederholen |

Ein Netzwerkfehler ist kein `Problem`: Er ist der eigene Fehler der Sprache (`URLError`, ein abgelehntes `fetch`, `Error::Transport`). Aufrufe laufen standardmäßig nach 30 Sekunden ab (`timeout`). Die SDKs wiederholen nicht von selbst; wiederhole einen Command nur mit einem Idempotenz-Schlüssel.

## Idempotenz

`idempotency_key` macht einen Command sicher wiederholbar. Derselbe Schlüssel mit demselben Payload gibt das erste Ergebnis unverändert zurück und führt nichts aus; das Ergebnis trägt dann die Warnung `dublette`. Derselbe Schlüssel mit einem anderen Payload ist `idempotency_conflict`. Eine Wiederholung kommt an einem Limit der Installation vorbei, das der erste Aufruf verbraucht hat, und verbraucht nichts davon; deine Rechte werden wie beim ersten Aufruf geprüft (ADR 0054). Leite den Schlüssel aus der Arbeit ab (ein Beleg-Hash, eine Bankumsatz-ID), nicht aus dem Versuch, damit ein neu gestartetes Harness den Schlüssel wiederholt.

Über einfaches REST ist der Schlüssel der Header `Idempotency-Key`: 1 bis 255 sichtbare ASCII-Zeichen, zum Beispiel eine UUID. Jeder Command, den ein angemeldeter Aufrufer sendet, nimmt einen (sein Eintrag im OpenAPI-Dokument listet den Parameter `Idempotency-Key`). Ein Schlüssel an einem Aufruf ohne Anmeldung oder an einem Installations-Command, und ein leerer, zu langer oder nicht-ASCII-Schlüssel, wird mit `validation` (422) abgelehnt, bevor etwas läuft; `detail` sagt, welcher Fall es ist. Queries ignorieren den Header. `POST /v1/files` nimmt ihn auch, und jedes Command-Tool über MCP nimmt ihn als Argument `idempotency_key` (dieselben Regeln, dieselben Antworten: eine Ablehnung oder ein Konflikt ist ein Tool-Ergebnis mit `isError` und dem `code`). Ein Schlüssel gilt pro Mandant, Command und Aufrufer. Das erste Ergebnis kommt zurück, wie es protokolliert wurde: Ein Geheimnis darin (ein neuer API-Schlüssel, ein einmal gezeigter Link) lautet `[secret]`, und ein Command, der sein eigenes Command-Log löscht (`mandant.delete`, `account.delete`), behält keinen Schlüssel.

## Begründung

Jeder Command, den ein Agent ausgibt, braucht eine nicht leere Begründung (sonst `validation`); der MCP-Server verlangt sie für jedes Tool. Mit einem API-Schlüssel über REST ist sie optional, aber sende sie: Sie wird mit dem Command im Command-Log gespeichert (GoBD-Nachweis, wer was warum getan hat) und erscheint in `history.list`.

## Listen

Jede Listen-Query nimmt dieselbe `Listenabfrage` (`text`, `von`, `bis`, `filter`, `sortierung`, `seite`, `pro_seite` bis 500, `format`) und antwortet eine Seite: `rows`, `gesamt` (nach den Filtern), `alle`, `seite`, `pro_seite`. Um alle Zeilen einer Liste zu lesen, nimm den Iterator, der Seite um Seite fragt:

- Python: `for zeile in d.rows("journal.list", {"filter": {...}})`
- TypeScript: `for await (const zeile of d.rows('journal.list', {...}))`
- Rust: `let rows: Vec<types::Buchung> = client.rows("journal.list", &params).await?`

Die `format`-Werte `csv`, `xlsx` und `pdf` liefern die Datei in `datei` (`dateiname`, `media_type`, `content`) für eine Query als Ganzes, nicht pro Seite.

## Dateien

`upload_path(path)` (`uploadPath`, `upload_path`) speichert eine Datei unverändert in der Belegablage und gibt ihren SHA-256-`hash` zurück. Der Medientyp folgt der Endung (`.pdf`, `.jpg`, `.png`, `.webp`, `.heic`, `.xml`), sofern nicht übergeben; die Instanz prüft, dass der Inhalt ist, was er behauptet. `upload(bytes, media_type)` ist dasselbe für Bytes im Speicher. Dann macht `beleg.deliver {seiten: [hash, ...]}` aus den gespeicherten Seiten einen Beleg, und `datei(hash)` gibt eine gespeicherte Datei oder einen Export zurück (die `download_url` von `mandant.export` endet mit seiner Referenz).

## Events und Webhooks

Jede Änderung hinterlässt Events in der Outbox. `event.types` listet die Typen mit ihren Feldern, `event.list` die Events des Mandanten mit dem Stand ihrer Zustellungen. Ein Harness, das per URL erreichbar ist, abonniert mit `webhook.create {url, ereignisse: [typ]}`; das Signatur-Secret wird einmal gezeigt.

Eine Zustellung ist `POST <url>` mit dem Body `{id, typ, at, daten}` und dem Header `Decuma-Signatur: t=<unix seconds>,v1=<hex HMAC-SHA256(secret, "<t>.<body>")>`. Prüf ihn mit dem SDK auf den rohen Bytes, die du bekommen hast, bevor du irgendetwas anderes parst:

- Python: `ereignis = verify_webhook(secret, header, body)` wirft `ValueError`
- TypeScript: `const ereignis = await verifyWebhook(secret, header, body)` lehnt ab
- Rust: `verify_webhook(secret, header, body, now)` gibt `Err(WebhookError)` zurück

Eine falsche Signatur, ein geänderter Body und eine Zustellung, die älter als fünf Minuten ist (Replay), werden abgelehnt. Das Ergebnis ist das Event; `typ` bleibt ein String, sodass ein Event-Typ, den eine spätere Version ergänzt, etwa die Verbrauchsmeldung eines Lese-Anbieters (`reading.usage`), ankommt wie jeder andere: nach `typ` verteilen, ignorieren, was du nicht kennst. Antworte innerhalb von 10 Sekunden mit 2xx; eine fehlgeschlagene Zustellung wird mit wachsender Verzögerung wiederholt, und ein Webhook, der dreimal hintereinander fehlschlägt, wird pausiert (`webhook.paused`). Die Zustellung ist mindestens einmal: nach `id` deduplizieren.

### Polling statt Webhooks

Ein Harness hinter einer Firewall hat keine URL zum Abonnieren. Es holt dieselben Events mit der Query `event.poll {nach, typen, anzahl}`: die Events seines Mandanten nach dem Cursor `nach`, die ältesten zuerst, jedes mit dem Body, den ein Webhook bekommt (`{id, typ, at, daten}`), höchstens `anzahl` (1 bis 500, Standard 100). Die Antwort ist `{ereignisse, cursor, mehr}`: Behalte `cursor` und gib ihn beim nächsten Mal als `nach` mit (speichere ihn, sodass ein Neustart weitermacht, wo er aufgehört hat); `mehr` sagt, dass weitere warten, also sofort noch einmal aufrufen statt zu schlafen. `typen` schränkt die Typen ein (aus `event.types`); der Cursor bewegt sich trotzdem an den anderen Typen vorbei. Die Zustellung ist mindestens einmal: Ein Harness, das zwischen der Verarbeitung eines Events und dem Speichern des Cursors anhält, sieht es noch einmal, also nach `id` deduplizieren.

Python:

```python
cursor = gespeichert() or 0
while True:
    antwort = d.event_poll({"nach": cursor, "types": ["buchung.posted"]})
    for e in antwort["events"]:
        verarbeiten(e)                      # route on e["type"]; dedupe on e["id"]
    cursor = antwort["cursor"]
    speichern(cursor)
    if not antwort["more"]:
        time.sleep(30)
```

TypeScript:

```ts
let cursor = gespeichert() ?? 0
for (;;) {
  const antwort = await d.query('event.poll', { nach: cursor, typen: ['buchung.posted'] })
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
        .event_poll(&types::EreignisHolenPayload { nach: Some(cursor), typen: Some(vec!["buchung.posted".into()]), anzahl: None })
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

`sdk/python/examples/ereignisse.py` führt diesen Loop gegen `decuma dev --seed muster-gmbh` aus (Teil von `scripts/sdk.sh test`). `event.list` ist die Liste für Menschen (mit dem Stand der Webhook-Zustellungen, die neuesten zuerst); ein Programm liest `event.poll`.

## Der Agent-Loop

`sdk/python/examples/agent.py`, `sdk/typescript/examples/agent.ts` und `sdk/rust/examples/agent.rs` sind ein Loop in drei Sprachen, gegen `decuma dev --seed muster-gmbh`:

1. Der Inhaber (eine Person, angemeldet) lässt den API-Schlüssel des Seeds bis 1000.00 allein buchen (`approval_policy.set_cell`).
2. Das Harness listet, nur mit dem Schlüssel, seine Tools (`access.tools`).
3. Für jeden Vorschlag (hier eine feste Liste; in einem echten Harness ein Modell) prüft es den Command als Dry Run (`command.check`): `abgelehnt` wird mit `code`, `detail` und `next_step` gemeldet, sodass der Vorschlagende korrigieren kann; `ausfuehrbar` wird mit Begründung und Idempotenz-Schlüssel ausgeführt; `braucht_menschen` beendet den Loop und übergibt.
4. Es prüft das Ergebnis im Journal, nicht in der Antwort, die es bekommen hat.

```sh
cargo build -p decuma-server --bin decuma
DECUMA_DEV_POSTGRES_URL=postgres://... target/debug/decuma dev --seed muster-gmbh   # gibt address und api-key aus
DECUMA_URL=http://127.0.0.1:<port> DECUMA_API_KEY=<api-key> python3 sdk/python/examples/agent.py
```

`scripts/sdk.sh test` startet die Instanz, übergibt die ausgegebene Adresse und den Schlüssel und führt die drei Beispiele aus; jedes prüft seine eigenen Ergebnisse (ein abgelehnter Vorschlag, einer ausgeführt, ein Halt bei `needs_human`, eine Buchung im Journal auch nach einem zweiten Lauf) und endet sonst mit einem Fehler-Code.

Ein eigener Anbieter für Lesen oder Entscheiden wird auf dieselbe Weise angeschlossen oder als Port: [Ports und Hooks](/docs/entwickler/ports-hooks).

Was der Loop dir überlässt: woher die Vorschläge kommen, wie ein Tool-Ergebnis und ein `Problem` dem Modell gezeigt werden, wie lange ein Mensch brauchen darf. Das ist das Harness; die Anwendungsschicht garantiert nur, dass nichts, was ein Harness tut, an der Freigaberichtlinie, der Begründung, der Idempotenz oder dem Log vorbeigeht.
