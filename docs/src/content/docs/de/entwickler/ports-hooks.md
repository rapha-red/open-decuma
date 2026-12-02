---
title: Ports und Hooks
description: "Einen eigenen Anbieter anschließen: die Ports für Lesen, Entscheiden, Hinweise, Bank und Agent-Runtime, Outbox-Consumer und Services eines eigenen Builds."
---

OpenDecuma bringt kein KI-Feature mit: keinen Modell-Anbieter, keine Prompts, keinen Agent, keinen Chat (ADR 0049). Es bringt das Werkzeug, um sie zu bauen: Ports mit typisierten Request- und Result-Schemas, die Events der Outbox und Webhooks, den Tool-Katalog mit Dry Run und Freigaberichtlinie ([SDKs](/docs/entwickler/sdks)), deterministische Fakes für Tests und `decuma dev`, und die SDKs. Ohne Anbieter funktioniert jeder Kernablauf von Hand: Ein Beleg wird ungelesen gespeichert und erfasst, indem seine Zeilen eingetippt werden, eine Kategorie wählt die Person oder eine Kontierungsregel.

Welches Modell, welchen Endpoint, welche Anweisungen und welche Schwelle du nimmst, ist deine Sache. Alles, was du einem Anbieter schickst, verlässt die Installation: Belege, ihr Inhalt und die Fakten einer Frage gehen dorthin, wohin deine Implementierung sie schickt.

Es gibt zwei Wege hinein. Beide sehen dieselben Commands, dieselbe Freigaberichtlinie und dasselbe Command-Log.

## Die Ports

| Port (Trait in `decuma_ports`) | Service, den du registrierst | Gefragt, wenn | Antwort |
|---|---|---|---|
| `Lesen::read_with_context(&[Seite], &MandantContext)` (Standard: `lesen(&[Seite])`) | `Lesung(Arc<dyn Lesen>)` | in `beleg.deliver`, einmal pro Beleg, mit dem, was der Leser über den Mandanten wissen darf (`MandantContext`: Kleinunternehmer-Status heute, eigene Namen, USt-IdNr.; sonst nichts), mit allen Seiten; ein Bild als seine vorbereitete Kopie (ADR 0053), nie eines unter den Qualitätsgrenzen | `Lesergebnis { felder, verbrauch, outcome }`: `felder` in der Form von `Belegdaten.felder` ([REST](/docs/entwickler/rest)), jedes Feld `{wert, zustand}` mit `zustand` `gelesen` oder `bitte_pruefen`; `None`, wenn nichts gelesen wurde. `outcome` (`ReadingOutcome`, Standard `filled`) ist, was du neben den Feldern verstanden hast, typisiert und abgeschlossen: `question` (eine `ReadingQuestion`: kind, field, options, proposed, free_text, und `flags`, auf die du daneben hinweist), `not_a_beleg` (reason: die Art des Dokuments), `recapture` (page, `CaptureProblem`-Code), `flagged` (`ReadingFlag`-Codes) |
| `Entscheiden::entscheiden(&Frage)` | `Entscheidung { port, schwelle }` | nach den Regeln bei `case.ready`, wenn eine gelesene Zeile keine Kategorie hat und keine Kontierungsregel gegriffen hat (ADR 0045) | `Antwort { wahrscheinlichkeiten, verbrauch }`: eine Wahrscheinlichkeit pro Option von `Frage.optionen`, 0 bis 1 |
| `HinweisQuelle::hinweise(jahr, angaben, &[Seite])` | `Hinweisquelle(Arc<dyn HinweisQuelle>)` | `notice.create_from_beleg` | `Vec<HinweisVorschlag>`: Titel, Norm und die vorgeschlagene Angabe; die Wirkung in Euro rechnet die Engine |

Die Garantien bleiben über dem Port, was immer du implementierst:

- Ein Bild wird vorbereitet, bevor ein Port es sieht (gerade gerückt, auf die Seite zugeschnitten, Kontrast; ADR 0053), und gegen die Qualitätsgrenzen geprüft (`file.quality_limits`, `DECUMA_CAPTURE_LIMITS`): Eine Seite darunter bekommt „Bitte neu aufnehmen“ mit einem Satz, warum, und der Port wird nicht gefragt. `Seite.hash` ist der Inhalts-Hash dessen, was du bekommst; eine Seite, die du schon gelesen hast, hat denselben Hash.
- Ein Anbieter bucht nie. Eine Lesung wird ein Vorschlag, den die Person bestätigt; eine Entscheidung wird nur dann ein Vorschlag, wenn die wahrscheinlichste Option der abgeschlossenen Menge deine `schwelle` erreicht, sonst eine Rückfrage (`kategorie_waehlen`) mit denselben Optionen. Eine Option außerhalb der Menge wird ignoriert; es gibt keine Standardantwort.
- Ein `Err`, oder eine Antwort, die keine Belegdaten sind, lässt den Beleg ungelesen gespeichert mit der Warnung `not_read`, genau wie ohne Anbieter.
- Jede Lesung, deine oder eine strukturierte E-Rechnung, durchläuft die Prüfungen ohne Anbieter (`decuma_buchhaltung::reading::reading_checks`, öffentlich): Netto plus Steuer ist Brutto pro Zeile und in Summe, Steuer ist Netto mal Satz auf den Cent, der Satz existiert am Tag der Leistung, das Format der USt-IdNr., Daten weder nach heute noch weit zurück, Aussteller bekannt, Aussteller nicht der Mandant selbst. Jedes Feld, das ein Befund nennt, wird auf `bitte_pruefen` gesetzt, gleich was du gesagt hast; ein Befund, der entscheidet, ob oder wo ein Betrag erklärt wird, hält den Vorgang für die Person an (kein `case.ready`). Die Art `rechnung` oder `kleinbetragsrechnung` folgt aus der Summe und der Grenze der Regeldaten, nicht aus deiner Antwort. Die Codes kommen als Warnungen des zustellenden Commands und als `hints` von `beleg.get` und `case.get` zurück.
- Die Rechnungsprüfungen der Erfassung laufen auch beim Lesen: Über der Kleinbetragsgrenze ist jede fehlende Angabe von § 14 Abs. 4 Satz 1 UStG eine Warnung `invoice_detail_missing.<requirement>` (`rechnungsnummer`, `leistungszeitpunkt`, ...) und hält den Vorgang an; eine Rechnung eines inländischen Ausstellers, die eine E-Rechnung hätte sein müssen, warnt `e_invoice_required`, öffnet eine Frage mit den drei Wegen (auf die E-Rechnung warten, `objektiver_nachweis`, `uebergangsregel_angenommen`, ohne Vorsteuer) und bekommt vor ihrer Antwort keinen Vorschlag und kein `case.ready`. `case.get` `held` nennt, was einen Vorgang anhält (`{codes: [...]}`, null, wenn freigegeben, gebucht oder geschlossen). `beleg.get` `e_invoice` sagt, ob ein Beleg eine E-Rechnung oder eine sonstige Rechnung ist, mit dem Profil einer strukturierten Datei und dem Prüfbericht einer Datei, die die Syntax- oder Schemaprüfung nicht bestanden hat; `credit_note` gibt die Art einer erhaltenen Gutschrift und die gebuchte Rechnung, die sie korrigiert.
- Dein Ergebnis erreicht die Person nur über Sätze, die die offene Schicht schreibt: Eine `question` wird eine Rückfrage `reading_question` (die Texte ihrer Optionen sind, was der Beleg zeigt), beantwortet mit `question.answer` (ein Options-Schlüssel, oder der getippte Text bei `free_text`), was das Feld als Angabe der Person schreibt und den Vorgang fortsetzt; die Arten `missing_supply_date` und `other_recipient` sind Fragen, deren Antworten rechtliche Wahlen sind, die die offene Schicht festlegt (`choices[]` mit `code`, `text` und den `inputs`, die eine Wahl nimmt, eine `note` zu einem Vorschlag, eine `warning`, die bleibt): `missing_supply_date` bietet über der Kleinbetragsgrenze `deduct` (Eingabe `leistungsdatum`, das Belegdatum als Vorschlag), `wait_for_amendment` und `without_vorsteuer` an, darunter nur den Tag; `other_recipient` öffnet die Rückfrage `empfaenger_weicht_ab` der Erfassung; `question.answer` nimmt den Code als `answer` und die Werte als `inputs`; `not_a_beleg` schreibt nichts und fragt, was mit der Datei geschieht (Rückfrage `not_a_beleg`: `keep_as_attachment` mit `buchung_id`, `close_not_relevant` mit `reason`, oder `is_a_beleg`); `recapture` lässt den Beleg ungelesen mit der Warnung `retake`, die die Seite nennt; `flagged`-Codes sind Hinweise des Vorgangs. `beleg.get` `reading_outcome` bewahrt, was du geantwortet hast.
- `verbrauch` (`Verbrauch { einheiten, kosten, modell }`, die eigene Zählung deines Anbieters) wird das Event `reading.usage` oder `decision.usage`, sodass du genau einmal aus der Outbox abrechnest.
- Ohne registrierten Entscheidungs-Port gibt es seinen Consumer nicht: Nichts wird gefragt, nichts ändert sich.
- Im Dry Run eines Commands (`dry_run: true`, [SDKs](/docs/entwickler/sdks)) handelt kein Port mit Wirkung nach außen: `decuma_server::dry_run_services` schließt im Zweifel. Es behält nur die Services, die es als sicher kennt (Einstellungen, die Zeitzone, die Belegablage), nimmt Mail an, ohne sie zu senden, und übergibt eine Übermittlung wie von Hand; jeder andere Service (die Ports für Lesen, Entscheiden, Hinweise, Bank, USt-IdNr. und Push, und jeder Service, den es nicht kennt) fehlt. Ein Build, der einen eigenen Port mit Wirkung nach außen registriert, registriert sein eigenes `decuma_commands::DryRunServices(fn(&Services) -> Services)` (es darf `dry_run_services` aufrufen und den eigenen Port auch austauschen); ein Handler, der außerhalb seiner Transaktion schreibt, prüft `ctx.dry_run`.
- Ein Build, der seinen Lese-Port pro Command statt für die Installation registriert (hinter einem Feature Flag, einem Guthaben oder einem Limit), registriert `ReadingOffered(Arc<dyn ReadingCheck>)` (`decuma_buchhaltung::eingang`): Es beantwortet, ob `beleg.read_again` für den Aufrufer jetzt lesen würde, was `beleg.get` als `can_read_again` meldet. Ohne es wird Lesen angeboten, wenn die Installation einen Lese-Port hat.

## Weg 1: den Trait implementieren (im Prozess)

Bau ein Binary, das die offenen Crates zusammen mit deinem Crate kompiliert (ADR 0008: Komposition zur Compile-Zeit, kein Laden von Plugins), und registriere deine Implementierung auf der Installation, bevor sie ausliefert:

```rust
use std::sync::Arc;
use decuma_ports::{Antwort, BoxFuture, Entscheiden, Entscheidung, Frage, Lesen, Lesergebnis, Lesung, Seite};

struct MyReader;

impl Lesen for MyReader {
    fn lesen<'a>(&'a self, seiten: &'a [Seite]) -> BoxFuture<'a, Result<Lesergebnis, String>> {
        Box::pin(async move {
            // Your provider: seiten[i].inhalt (bytes), .medientyp, .hash (SHA-256 of inhalt:
            // the same bytes give the same hash, a cache key), .stored_hash (the page as stored).
            todo!("read the fields of the Beleg")
        })
    }
}

struct MyDecider;

impl Entscheiden for MyDecider {
    fn entscheiden<'a>(&'a self, frage: &'a Frage) -> BoxFuture<'a, Result<Antwort, String>> {
        Box::pin(async move {
            // frage.frage (text), frage.optionen (the closed set of keys), frage.kontext (facts, JSON).
            todo!("a probability per option")
        })
    }
}

// In your build's Build::open (below), after decuma_server::App::open(..):
let services = (*app.exec.services)
    .clone()
    .with(Lesung(Arc::new(MyReader)))
    .with(Entscheidung { port: Arc::new(MyDecider), schwelle: MY_THRESHOLD });
app.exec.services = Arc::new(services);
```

Teste zuerst gegen die Fakes: `App::mit_lesung_fake()`, `App::mit_entscheidung_fake(schwelle)` und `App::mit_hinweisquelle_fake()` geben dir denselben Ablauf mit Antworten, die du setzt (`LesungFake::setzen`, `EntscheidungFake::setzen` oder `danach`). Unter `decuma dev` antwortet `DECUMA_READING=fake`, was `PUT /dev/lesung/{hash}` gesetzt hat, `DECUMA_DECISION=fake` registriert einen Entscheidungs-Port, der nichts antwortet (jede Frage wird die Rückfrage), und `DECUMA_NOTICE_SOURCE=fake` antwortet, was `PUT /dev/hinweisquelle/{hash}` gesetzt hat. Außerhalb von `dev` verhindern diese Werte den Start.

## Weg 2: ein externer Dienst mit dem SDK (außerhalb des Prozesses)

Ein eigenes Programm mit einem API-Schlüssel tut, was eine Person in der App tun würde, über dieselben Commands ([SDKs](/docs/entwickler/sdks)). Es braucht kein Rust und keinen neuen Build:

1. Arbeit finden: `inbox.list` mit `zustand` `neu` (ungelesen gespeichert), oder die Events `case.ready` und `question.opened` per Webhook oder `event.poll`.
2. Die Seiten lesen: `beleg.get` für die Seiten-Hashes (`seiten[].hash`), `datei(hash)` für die Bytes.
3. Das Ergebnis als Command mit Begründung schreiben: `beleg_data.correct` mit den gelesenen Werten (ein neuer Belegdaten-Satz; der frühere bleibt lesbar; ein Feld, das du weglässt, behält seinen erfassten Wert, `clear` entfernt eines), oder `question.answer` mit einer der `antworten` der Rückfrage.
4. Zuerst als Dry Run mit `command.check`, oder mit `dry_run: true` am Command, um auch die Antwort seines Handlers zu sehen ([SDKs](/docs/entwickler/sdks)); was die Freigaberichtlinie des Schlüssels nicht allein erlaubt, wartet auf eine Person. `command.basis` sagt, was hinter einem Vorschlag steht (eine Regel, die ihn erzeugen würde, ein gleicher Vorgang, den eine Person gebucht hat, der eine Kandidat des Abgleichs), sodass der Person gezeigt wird, warum er vorgeschlagen ist.

```python
from decuma import Decuma

d = Decuma.from_env()  # DECUMA_URL, DECUMA_API_KEY

def read(pages: list[bytes]) -> dict:
    raise NotImplementedError("your provider: return BelegdatenEingabe")

for zeile in d.zeilen("inbox.list", {"filter": {"zustand": ["neu"]}}):
    for beleg_id in zeile["beleg_ids"]:
        beleg = d.query("beleg.get", {"beleg_id": beleg_id})
        pages = [d.datei(s["hash"]) for s in beleg["seiten"]]
        d.command("beleg_data.correct", {"beleg_id": beleg_id, "belegdaten": read(pages)},
                  begruendung="read by my provider")
```

Die Feldnamen der Liste und des Belegs stehen in der [API-Referenz](/docs/referenz/api) und den SDK-Typen; rechne deinen Anbieter auf deiner Seite ab.

## Der Bank-Port

`decuma_ports::bank::BankData` (ADR 0051), registriert als `Bank(Arc<dyn BankData>)` auf dieselbe Weise wie die Ports oben (Weg 1):

| Methode | Antwort |
|---|---|
| `accounts()` | `Vec<BankAccountInfo>`: `{iban, name?, currency}` |
| `statement(iban, from, to)` | `BankStatement`: `{currency, opening_balance: {date, amount}, closing_balance: {date, amount}, transactions: [BankTransaction]}`, die gebuchten Zeilen von `from` bis `to` (einschließlich); `BankTransaction` = `{booking_date, value_date?, amount, name?, iban?, reference_text?, bank_reference?, end_to_end_reference?}`, `amount` Gutschrift positiv mit höchstens zwei Nachkommastellen, `name` und `iban` der Gegenseite |

`bank_transaction.fetch {bank_account_id, first_day, last_day}` fragt den Port und übergibt den Auszug an `bank_transaction.deliver`: Er wird als Beleg aufbewahrt, bekannte Zeilen werden übersprungen, und der Anfangssaldo muss die vorhandenen Zeilen fortsetzen ([REST, Books 2: bank import](/docs/entwickler/app-vertrag#books-2-bank-import)). Ein Auszug in einer anderen Währung als EUR wird abgelehnt; der Port bucht nie. `bank_connection.accounts` listet, was `accounts()` liefert.

**Ohne Rust: der HTTP-Anbieter.** `DECUMA_BANK=http` mit `DECUMA_BANK_URL` (und optional `DECUMA_BANK_API_KEY`, gesendet als `Authorization: Bearer`) fragt einen Dienst, den du vor deiner Bank betreibst:

- `GET {DECUMA_BANK_URL}/accounts` antwortet `{"accounts": [BankAccountInfo]}`.
- `GET {DECUMA_BANK_URL}/accounts/{iban}/statement?from=YYYY-MM-DD&to=YYYY-MM-DD` antwortet ein `BankStatement`.

Feldnamen wie oben; Daten `YYYY-MM-DD`, Beträge als Dezimal-Strings (`"-19.50"`); unbekannte Felder werden ignoriert. Jeder Status außer 2xx ist ein Fehler, abgelehnt mit `conflict` und dem Dateiimport als nächstem Schritt. Zum Beispiel:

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

Unter `decuma dev` bietet `DECUMA_BANK=fake` an, was `PUT /dev/bank` mit `{account: BankAccountInfo, statement?: BankStatement}` gesetzt hat; in Tests `App::mit_bank_fake()`.

## Der Agent-Runtime-Port

`decuma_ports::runtime::AgentRuntime` (ADR 0051) ist für eine Runtime, die im selben Prozess läuft. Die Installation ruft `on_event(event, toolbox)` für jedes Event eines Mandanten auf (`RuntimeEvent {mandant_id, id, type, data, at}`, der Body, den ein Webhook bekommt), mindestens einmal und in Reihenfolge. Die `Toolbox` ist an den Agent der Runtime auf diesem Mandanten gebunden und ist ihr einziger Weg hinein:

| Methode | Was sie ist |
|---|---|
| `tools()` | der Tool-Katalog (`access.tools`): Name, Art, Schemas, Freigabeklasse, Markierungen |
| `query(name, payload)` | eine Query, nur lesend |
| `check(&ToolCall)` | der Dry Run (`command.check`): `Verdict::Executable`, `NeedsHuman(Refusal)` oder `Refused(Refusal)`; nichts ändert sich, nichts wird protokolliert |
| `execute(&ToolCall)` | der Command als Agent: `Outcome::Executed {output}`, `NeedsHuman(Refusal)` (eine Bestätigung wird eingereiht, wo der Command das erlaubt) oder `Refused(Refusal)` |

`ToolCall` = `{command, payload, rationale, idempotency_key?, origin?}`; `rationale` ist die Begründung, die im Verlauf gespeichert wird, und ein Command ohne sie wird abgelehnt. `origin` `{kind, id, display_name}` nennt, woher der Aufruf kommt (deine Automatisierung): Es wird mit dem Eintrag protokolliert, und der Verlauf zeigt es als Untertitel des Agents ([REST](/docs/entwickler/rest)). `Refusal` = `{code, detail, next_step?}`. Jeder Aufruf durchläuft die Freigaberichtlinie des Agents und landet im Command-Log wie ein Aufruf über REST oder MCP.

Der Agent handelt für ein Konto: `on_behalf_of` von `AgentToolbox` und `RuntimeConsumer` (im Actor `Agent {id, on_behalf_of}`). Jeder Aufruf hat genau die Rechte dieses Kontos auf dem Mandanten, wie ein Schlüssel, den es angelegt hat: die des Inhabers sind unbeschränkt; die eines Teammitglieds sind die seines Zugriffs, „Sieht Lohn“ eingeschlossen (Lohn-Queries abgelehnt, Lohnzeilen auf jeder Oberfläche verborgen); auf einem Mandanten, zu dem das Konto keinen Zugang hat, ist jeder Aufruf `not_found`. Setz es auf die Person, für die der Lauf arbeitet (die gefragt hat, oder die einen geplanten Lauf eingerichtet hat). Ohne (`None`) hat der Agent die Standardrechte eines Teammitglieds ohne „Sieht Lohn“ und liest nie Lohn. Eine Regel oder ein Webhook, den der Agent anlegt, handelt innerhalb der Rechte desselben Kontos.

Registriere ihn als Outbox-Consumer deines Builds, wie unten.

Was die Runtime mit einem Event macht (auf welche Events sie reagiert, wie sie plant, welches Modell sie fragt, wie sie vermeidet, auf die Events ihrer eigenen Commands zu reagieren), ist deine Sache; der offene Build bringt keine Runtime mit. Teste gegen `AgentRuntimeFake`, der eine vorgegebene Liste von Aufrufen beim ersten Event eines Typs als Dry Run prüft und ausführt und jedes Urteil und Ergebnis aufbewahrt.

Außerhalb des Prozesses braucht eine Runtime keinen Port: Dieselben Tools sind über das Netz mit einem API-Schlüssel erreichbar, Events per Webhook oder `event.poll` ([SDKs, der Agent-Loop](/docs/entwickler/sdks#der-agent-loop)).

## Consumer und Services beim Start registrieren

Ein Build, der die offenen Crates mit seinen eigenen kompiliert, implementiert `decuma_server::Build` und ruft `decuma_server::run(&MyBuild { .. })` aus seinem `main` auf; `serve` und `dev` starten ihn dann ohne Fork von `serve()`:

- `consumers(&app)`: Outbox-Consumer (`decuma_commands::outbox::Consumer`), die derselbe Dispatcher nach den eingebauten ausführt (Regeln, Entscheidung, Webhooks, Benachrichtigungen). Jeder bekommt jedes Event jedes Mandanten und Kontos mindestens einmal und pro Mandant in Reihenfolge, mit eigenem Zustellstand und Dead Letters unter seinem `name()`, sodass ein neuer Consumer mit den schon vorhandenen Events beginnt. Dedupliziere nach Event-ID. Zwei Consumer unter einem Namen verhindern den Start.
- Ein Service `decuma_meldung::eric::EricGuard(Arc<dyn EricAllowed>)` in `open(..)`: zur Laufzeit gefragt, ob ein Mandant den Weg `eric` jetzt nutzen darf (ein Feature Flag in seinem aktuellen Stand, ein Tarif). Seine Ablehnung wird auf dem Weg vor einer Freigabe gezeigt und lehnt jede Übermittlung darauf ab, bevor etwas beginnt, auch mit einem früher gespeicherten Zertifikat; ohne ihn ist der Weg offen, wo das Flag `eric` an und ein Zertifikat gespeichert ist.
- `jobs(&app)`: Hintergrunddienste, die laufen, solange der Server läuft (die des offenen Builds: die Uhr der Instanz, einmal pro Minute).
  Ein Job oder Worker, der viele Mandanten aus einer Warteschlange bedient, wartet mit `decuma_commands::turn::patient(at_most, future)` kurz auf einen beschäftigten: Ein Command darin wartet höchstens `at_most` auf den Zug seines Mandanten (oder Kontos), antwortet dann `busy` (nichts wurde getan, später noch einmal versuchen), und nie länger als `TurnWait` der Installation (30 Sekunden). Ohne es hält ein Mandant mit einem langen Command (eine Übermittlung dauert Minuten) jeden deiner Worker, der ihn erreicht, 30 Sekunden fest, und die anderen Mandanten warten dahinter. Die Outbox-Consumer laufen schon darin (zwei Sekunden, länger nach einigen beschäftigten Durchläufen).
- `open(..)`: die App mit den Services des Builds (Ports wie `Lesung`, `Entscheidung`, `Bank`) und seinen zusätzlichen Routen.

Der offene Build registriert keinen eigenen Consumer: Ohne einen ändert sich nichts. Mit dem Agent-Runtime-Port oben:

```rust
use std::sync::Arc;

use decuma_commands::outbox::Consumer;
use decuma_commands::runtime::RuntimeConsumer;
use decuma_ports::runtime::AgentRuntime;
use decuma_server::{App, Build, Open};

/// The open build plus a runtime of your own.
struct MyBuild {
    runtime: Arc<dyn AgentRuntime>,
    agent: decuma_core::Uuid,
    /// The Account the Agent acts for: its rights, "Sieht Lohn" included, on every Mandant.
    on_behalf_of: Option<decuma_core::AccountId>,
}

impl Build for MyBuild {
    fn consumers(&self, app: &App) -> Vec<Arc<dyn Consumer>> {
        vec![Arc::new(RuntimeConsumer {
            name: "my_runtime",
            exec: app.exec.clone(),
            runtime: self.runtime.clone(),
            agent: self.agent,
            on_behalf_of: self.on_behalf_of,
        })]
    }
    // Everything else as the open build has it.
    fn entries(&self) -> Vec<decuma_commands::Entry> {
        Open.entries()
    }
    fn flags(&self) -> Vec<decuma_commands::Flag> {
        Open.flags()
    }
    fn migrator(&self) -> decuma_store::Migrator {
        Open.migrator()
    }
    fn registrierung(&self) -> decuma_mandant::Registrierung {
        Open.registrierung()
    }
    fn open(
        &self,
        db: sqlx::PgPool,
        clock: Arc<dyn decuma_core::Clock>,
        registry: decuma_commands::Registry,
        ablage: decuma_belege::Ablage,
        dev: bool,
    ) -> anyhow::Result<(App, axum::Router)> {
        Open.open(db, clock, registry, ablage, dev)
    }
}
```

Dieses Beispiel wird von `crates/decuma-server/tests/startup.rs` kompiliert und ausgeführt.
