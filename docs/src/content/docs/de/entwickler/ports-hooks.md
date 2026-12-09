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
| `Entscheiden::calibration()` (Standard: keine) | derselbe | `auto_booking.get` und jede automatische Buchung (ADR 0062) | `Vec<Calibration { kind, threshold, precision, wilson_lower, cases, version }>`: was du je Fragenart (`category`: die Kategorie einer Belegzeile) bei diesem Wert gemessen hast; die Schwelle des automatischen Buchens, wo der Inhaber keine gesetzt hat |
| `ReadBescheid::read_bescheid(&[Seite])` (Modul `decuma_ports::bescheid`) | `BescheidReader(Arc<dyn ReadBescheid>)` | `bescheid.read`, einmal je hochgeladenem Bescheid, mit allen Seiten (ein PDF, ein Scan oder mehrere Fotos eines Bescheids); Bilder als vorbereitete Kopie, nie eines unter den Qualitätsgrenzen | `BescheidReading { steuerart, year, steuernummer, date, kind, rows, verbrauch }`; siehe [Der Bescheid-Leser](#der-bescheid-leser) |
| `HinweisQuelle::hinweise(jahr, angaben, &[Seite])` | `Hinweisquelle(Arc<dyn HinweisQuelle>)` | `notice.create_from_beleg` | `Vec<HinweisVorschlag>`: Titel, Norm und die vorgeschlagene Angabe; die Wirkung in Euro rechnet die Engine |

Die Garantien bleiben über dem Port, was immer du implementierst:

- Ein Bild wird vorbereitet, bevor ein Port es sieht (gerade gerückt, auf die Seite zugeschnitten, Kontrast; ADR 0053), und gegen die Qualitätsgrenzen geprüft (`file.quality_limits`, `DECUMA_CAPTURE_LIMITS`): Eine Seite darunter bekommt „Bitte neu aufnehmen“ mit einem Satz, warum, und der Port wird nicht gefragt. `Seite.hash` ist der Inhalts-Hash dessen, was du bekommst; eine Seite, die du schon gelesen hast, hat denselben Hash.
- Ein Anbieter bucht nie. Eine Lesung wird ein Vorschlag, den die Person bestätigt; eine Entscheidung wird nur dann ein Vorschlag, wenn die wahrscheinlichste Option der abgeschlossenen Menge deine `schwelle` erreicht, sonst eine Rückfrage (`kategorie_waehlen`) mit denselben Optionen. Eine Option außerhalb der Menge wird ignoriert; es gibt keine Standardantwort. Allein gebucht wird ein Vorschlag nur unter „Automatisch buchen ab Konfidenz“ des Mandanten (ADR 0062): jede Kategorie mindestens bei der Schwelle ihrer Art (der des Inhabers, sonst deiner kalibrierten; ohne beide nie), innerhalb der Betragsgrenze, nichts hält den Vorgang an; die Wahrscheinlichkeit liest die Engine aus deiner gespeicherten Antwort.
- Ein `Err`, oder eine Antwort, die keine Belegdaten sind, lässt den Beleg ungelesen gespeichert mit der Warnung `not_read`, genau wie ohne Anbieter.
- Jede Lesung, deine oder eine strukturierte E-Rechnung, durchläuft die Prüfungen ohne Anbieter (`decuma_buchhaltung::reading::reading_checks`, öffentlich): Netto plus Steuer ist Brutto pro Zeile und in Summe, Steuer ist Netto mal Satz auf den Cent, der Satz existiert am Tag der Leistung, das Format der USt-IdNr., Daten weder nach heute noch weit zurück, Aussteller bekannt, Aussteller nicht der Mandant selbst. Jedes Feld, das ein Befund nennt, wird auf `bitte_pruefen` gesetzt, gleich was du gesagt hast; ein Befund, der entscheidet, ob oder wo ein Betrag erklärt wird, hält den Vorgang für die Person an (kein `case.ready`). Die Art `rechnung` oder `kleinbetragsrechnung` folgt aus der Summe und der Grenze der Regeldaten, nicht aus deiner Antwort. Die Codes kommen als Warnungen des zustellenden Commands und als `hints` von `beleg.get` und `case.get` zurück.
- Die Rechnungsprüfungen der Erfassung laufen auch beim Lesen: Über der Kleinbetragsgrenze ist jede fehlende Angabe von § 14 Abs. 4 Satz 1 UStG eine Warnung `invoice_detail_missing.<requirement>` (`rechnungsnummer`, `leistungszeitpunkt`, ...) und hält den Vorgang an, auch bei einem als `sonstiges` gelesenen Beleg (Rechnung ist jedes Dokument, das über eine Leistung abrechnet, § 14 Abs. 1 UStG); ein als `sonstiges` gelesener Beleg mit Steuersatz warnt und hält außerdem `not_an_invoice`, weil die Erfassung seine Vorsteuer ablehnt; eine Rechnung eines inländischen Ausstellers, die eine E-Rechnung hätte sein müssen, warnt `e_invoice_required`, öffnet eine Frage mit den drei Wegen (auf die E-Rechnung warten, `objektiver_nachweis`, `uebergangsregel_angenommen`, ohne Vorsteuer) und bekommt vor ihrer Antwort keinen Vorschlag und kein `case.ready`. `case.get` `held` nennt, was einen Vorgang anhält (`{codes: [...]}`, null, wenn freigegeben, gebucht oder geschlossen). `beleg.get` `e_invoice` sagt, ob ein Beleg eine E-Rechnung oder eine sonstige Rechnung ist, mit dem Profil einer strukturierten Datei und dem Prüfbericht einer Datei, die die Syntax- oder Schemaprüfung nicht bestanden hat; `credit_note` gibt die Art einer erhaltenen Gutschrift und die gebuchte Rechnung, die sie korrigiert.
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

## Der Bescheid-Leser

`bescheid.read {pages, skip_quality_check?}` nimmt die mit `file.store` abgelegten Dateien (ein PDF, ein Scan oder mehrere Fotos eines Bescheids, in Seitenfolge), legt sie als einen Beleg mit Seiten ab und fragt deinen `ReadBescheid`, wenn einer registriert ist. Jeder Wert, den du lieferst, ist ein `Read { value, confidence, position? }`: `confidence` deine eigene Bewertung von 0 bis 1, `position` die Seite (ab 1) und der Rahmen als Anteile der Seite (`x`, `y`, `width`, `height` von links oben). Alle Werte sind optional; lass weg, was du nicht lesen konntest.

| Feld | Wert |
|---|---|
| `steuerart` | `koerperschaftsteuer`, `gewerbesteuer`, `umsatzsteuer` oder `einkommensteuer` |
| `year` | das Jahr, für das die Steuer festgesetzt wird |
| `steuernummer` | wie gedruckt; die offene Schicht vergleicht nur ihre Ziffern |
| `date` | das Datum des Bescheids (`YYYY-MM-DD`) |
| `kind` | `jahresbescheid`, `vorauszahlungsbescheid`, `geaendert`, `gemeinde` oder `zinsbescheid` |
| `rows` | `[{key, amount}]`: `key` der Schlüssel der Bescheidzeile, wie `bescheid.record` `angaben.rows` ihn nimmt (`zu_versteuerndes_einkommen`, `koerperschaftsteuer`, `solidaritaetszuschlag`, `angerechnete_vorauszahlungen_koerperschaftsteuer`, `abschlusszahlung_koerperschaftsteuer`, ...). Die Beschriftung im Bescheid ist nicht vorgegeben: sie den Schlüsseln zuzuordnen ist dein Teil |

Was über dem Port bleibt:

- Die Zuordnung ist deterministisch und gehört der offenen Schicht: Steuerart und Jahr nennen die abgegebenen Meldungen (übermittelt oder als anderswo abgegeben erfasst); genau eine wird vorgeschlagen (`assignment.outcome` `proposed`), keine, wenn es keine Kandidatin gibt (`no_match`), mehr als eine (`ambiguous`) oder die eine unter einer anderen Steuernummer abgegeben wurde (`steuernummer_differs`). `filed` listet jede abgegebene Meldung zur eigenen Wahl.
- `bescheid.read` erfasst nichts von dem, was du liest. Die Person übernimmt die Werte ("Passt") mit `bescheid.record` (`beleg_id`, `steuerart` und `year` der gewählten Meldung, `angaben.rows`); dann folgen Vergleich und Einspruchsfrist wie bei getippten Werten.
- Ein `Err` lässt den Bescheid abgelegt und ungelesen, mit der Warnung `not_read`; ohne registrierten Leser ist `reading` `null` und die Werte werden getippt. `verbrauch` wird zum Event `reading.usage` mit der `beleg_id`. Im Probelauf fehlt der Leser.

```rust
use decuma_ports::bescheid::{BescheidReader, BescheidReading, ReadBescheid};
use decuma_ports::{BoxFuture, ReadError, Seite};

struct MeinBescheidLeser;

impl ReadBescheid for MeinBescheidLeser {
    fn read_bescheid<'a>(&'a self, pages: &'a [Seite]) -> BoxFuture<'a, Result<BescheidReading, ReadError>> {
        Box::pin(async move { todo!("Kopf und Zeilen des Bescheids lesen") })
    }
}

// registriert wie die Ports oben:
// services.with(BescheidReader(Arc::new(MeinBescheidLeser)))
```

Teste gegen den Fake: `App::mit_bescheid_reader_fake()` antwortet, was `BescheidReaderFake::set(hash, reading)` für den Hash der ersten Seite (wie abgelegt oder vorbereitet) gesetzt hat; unter `decuma dev` `DECUMA_BESCHEID_READING=fake` mit `PUT /dev/bescheid_reading/{hash}` und einem `BescheidReading` als Body.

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

## Der Consent-Port

`decuma_ports::bank::BankConsent` (ADR 0058), neben `BankData` und registriert als `Consent(Arc<dyn BankConsent>)`: Live-Zugriff, nur lesend, je Mandant über eine Einwilligung, die der Kontoinhaber bei der Bank gibt, für begrenzte Zeit gültig. Jede Einwilligung ist ein Bankzugang (`bank_connection.*`, [App-Vertrag](/docs/entwickler/app-vertrag)). Keine Methode ruft einen Zahlungs-Endpoint auf.

| Methode | Antwort |
|---|---|
| `provider()` | der Anbieter-Schlüssel, der mit jedem Bankzugang gespeichert wird |
| `banks(country, psu_type?)` | `Vec<BankInfo>`: `{name, country, logo?}`, die Banken der Bankauswahl (`bank_connection.banks`); ein Anbieter darf die Liste einen Tag zwischenspeichern |
| `start(aspsp, psu_type, redirect_url, valid_until, state)` | die URL, die der Kontoinhaber öffnet; die Bank schickt ihn zurück an `redirect_url` (`{installation}/bank/callback`) mit `state` und `code` oder `error`. `aspsp` = `{name, country}`, `psu_type` `business` oder `personal`; `valid_until` die längste erbetene Gültigkeit (180 Tage), der Anbieter gewährt höchstens, was die Bank erlaubt |
| `complete(code)` | `ConsentSession {session_id, accounts, valid_until}` |
| `accounts(session_id)` | `Vec<ConsentAccount>`: `{identification_hash, uid, iban?, currency, name?, cash_account_type?}`; `identification_hash` ist die Identität des Kontos über Sessions hinweg (der Bindungsschlüssel), `uid` seine ID in dieser Session |
| `statement(session_id, account_uid, range, psu?)` | `ConsentStatement`: `{currency, opening_balance?, closing_balance?, transactions, rows_refused}`, ohne Salden, wenn die Bank keine nennt (geliefert ohne Saldenprüfung), `rows_refused` die Zeilen, die der Anbieter nicht lesen konnte (kein Buchungstag, andere Währung, unvollständig); `range` `Longest` (die ganze Historie) oder `Days {from, to}`; `psu` die Header der Person vor dem Bildschirm, nur bei einem Abruf, den eine Person gestartet hat |
| `status(session_id)` | `Active`, `Expired`, `Closed` oder `Revoked` (bei der Bank), gelesen nach einem fehlgeschlagenen Abruf |
| `revoke(session_id)` | beendet die Session beim Anbieter |

Fehler sind `ConsentError {code, http_status?, rate_limited}`: nur Code und Status des Anbieters, nie ein Antwort-Body, eine Session-ID, ein Code oder ein Token, denn der Code gelangt in `last_error`, Logs und Ablehnungen. Die Session-ID geht in den Secret-Store (Art `bank_session`, mit Mandant, Art und Bankzugang als zugeordneten Daten; nicht im Mandanten-Export, daher wird `DECUMA_SECRET_KEY` gebraucht); Callback-Code, State und Session-ID gelangen nie in einen protokollierten Payload, ein Event, eine Logzeile oder einen Fehlertext; das Command-Log behält `sha256(code)`; `ConsentSession` gibt seine Session-ID als `***` aus.

**Einen Anbieter erweitern.** Ein Anbieter wird durch eine weitere Implementierung des Traits erweitert, die ihn hält und an ihn delegiert: Schritte vor `start` (etwa das Konto zuerst beim Anbieter registrieren) oder nach `revoke`. Registriere den Wrapper als Service `Consent`; sonst ändert sich nichts.

Unter `decuma dev` bietet `DECUMA_BANK_CONSENT=fake` das Fake (`ConsentFake`): `banks` listet fünf synthetische Banken (vier in DE, eine in FR); `start` beantwortet die Redirect-URL selbst mit `state` und einem Fake-`code`, so läuft der ganze Ablauf ohne Bank; `PUT /dev/bank_consent` mit `{account: ConsentAccount, opening_balance: BankBalance, transactions?: [BankTransaction]}` setzt ein Konto, das jede Session anbietet. In Tests `App::mit_consent_fake()`.

### Enable Banking

`decuma_ports::enable_banking::EnableBanking` (ADR 0059) liest Konten, Salden und gebuchte Zeilen über die dokumentierte Kontoinformations-API von Enable Banking (https://enablebanking.com/docs/api/reference/), der Anbieter des Consent-Ports aus ADR 0058. Bring deine eigene Anwendung mit: Registriere eine bei Enable Banking für Kontoinformationen, behalte ihren privaten Schlüssel auf dem Server und setz `DECUMA_BANK_CONSENT=enable_banking` mit

| Variable | Bedeutung |
|---|---|
| `DECUMA_BANK_EB_APP_ID` | die Application-ID (gesendet als `kid` des Request-Tokens) |
| `DECUMA_BANK_EB_KEY_FILE` | Pfad des privaten Schlüssels der Anwendung, PEM (PKCS#8 oder PKCS#1); nur für den Benutzer des Servers lesbar |

Jede Anfrage trägt ein JWT RS256 (`iss` enablebanking.com, `aud` api.enablebanking.com, eine Stunde gültig). Der Anbieter ruft nur `GET /aspsps`, `POST /auth`, `POST /sessions`, `GET`/`DELETE /sessions/{id}` und `GET /accounts/{uid}/details|balances|transactions` auf; ein Zahlungs-Endpoint lässt sich nicht bauen (ein Test wacht darüber). Redirects werden nicht verfolgt; ein Proxy aus der Umgebung (`HTTPS_PROXY`) wird genutzt.

- **Einwilligung**: `POST /auth` mit `access.valid_until` = das erbetene `valid_until`, höchstens jetzt + `maximum_consent_validity` der Bank, und `transactions_extended_history: true`; der Callback-Code wird zur Session (`POST /sessions`); Konten ohne `identification_hash` bleiben außen vor. Session-Status `AUTHORIZED` ist `Active`, `EXPIRED` `Expired`, `CLOSED` und `INVALID` `Closed`, `REVOKED` `Revoked`, ebenso, wenn der Anbieter den Abruf mit `EXPIRED_SESSION`, `CLOSED_SESSION` oder `REVOKED_SESSION` ablehnt; jeder andere Status ist ein Fehler (`SESSION_NOT_AUTHORIZED`), so bleibt der Abruf vorübergehend.
- **Bankliste**: `EnableBanking::aspsps(country, psu_type?)`, `GET /aspsps`, einmal am Tag gelesen: Name, Logo, PSU-Typen, Dauer der Einwilligung, verlangte PSU-Header; `banks` (die Bankauswahl) gibt Name, Land und Logo derselben Liste.
- **Auszüge**: der erste Abruf `strategy=longest`, spätere `strategy=default` mit `date_from`/`date_to`; Seiten, bis `continuation_key` null ist; `WRONG_CONTINUATION_KEY` startet den Zeitraum einmal neu. PSU-Header nur bei einem Abruf, den ein Nutzer gestartet hat, und dann jeder Header, den die Bank verlangt, oder keiner.
- **Abbildung**, für jede Bank gleich, jedes optionale Feld darf fehlen: nur `BOOK`-Zeilen; Buchungstag, sonst Valuta, sonst Transaktionsdatum (keins: abgelehnt und gezählt); Betrag aus dem Dezimal-String, Gutschrift positiv (`CRDT`), Lastschrift negativ (`DBIT`); andere Währung als die des Kontos: abgelehnt und gezählt; Name und IBAN des Zahlers bei einer Gutschrift, des Empfängers bei einer Lastschrift, die eigene IBAN entfällt; Verwendungszweck = `remittance_information` mit Zeilenumbrüchen verbunden, dazu `reference_number`, wenn nicht enthalten; `entry_reference` ist die Bankreferenz; die Ende-zu-Ende-Referenz aus einem `EREF+`-Tag; `transaction_id` wird nie genutzt. Endsaldo aus `CLBD`, sonst `ITBD` (nie `XPCD`, `CLAV`, `ITAV`), auf den Zeitraum zurückgerechnet (ein `CLBD` ohne `reference_date` wird nicht genutzt, ein `ITBD` ohne gilt als jetzt); ohne einen oder mit einem außerhalb des Zeitraums hat der Auszug keine Salden. Abgelehnte Zeilen werden in `rows_refused` und in der Logzeile jedes Abrufs gezählt.
- **Fehler**: ein `ConsentError` mit Fehlercode und HTTP-Status des Anbieters (`HTTP_ERROR`, wenn er keinen nannte), `UNREACHABLE` oder `TIMEOUT` ohne Antwort; Session-IDs, Code, State und Schlüssel erscheinen nie darin. `ASPSP_RATE_LIMIT_EXCEEDED` oder 429 setzt `rate_limited`.

## Der Agent-Runtime-Port

`decuma_ports::runtime::AgentRuntime` (ADR 0051) ist für eine Runtime, die im selben Prozess läuft. Die Installation ruft `on_event(event, toolbox)` für jedes Event eines Mandanten auf, das ihr Agent lesen darf (`RuntimeEvent {mandant_id, id, type, data, at}`, der Body, den ein Webhook bekommt), mindestens einmal und in Reihenfolge: keins eines Mandanten, auf den das Konto, für das er handelt, keinen Zugang hat, und ohne „Sieht Lohn“ keins, das eine Lohnzeile nennt, so wie `event.poll` entscheidet (`Policy::event_visible`). Die `Toolbox` ist an den Agent der Runtime auf diesem Mandanten gebunden und ist ihr einziger Weg hinein:

| Methode | Was sie ist |
|---|---|
| `tools()` | der Tool-Katalog (`access.tools`): Name, Art, Schemas, Freigabeklasse, Markierungen |
| `query(name, payload)` | eine Query, nur lesend |
| `check(&ToolCall)` | der Dry Run (`command.check`): `Verdict::Executable`, `NeedsHuman(Refusal)` oder `Refused(Refusal)`; nichts ändert sich, nichts wird protokolliert |
| `execute(&ToolCall)` | der Command als Agent: `Outcome::Executed {output}`, `NeedsHuman(Refusal)` (eine Bestätigung wird eingereiht, wo der Command das erlaubt) oder `Refused(Refusal)` |

`ToolCall` = `{command, payload, rationale, idempotency_key?, origin?}`; `rationale` ist die Begründung, die im Verlauf gespeichert wird, und ein Command ohne sie wird abgelehnt. `origin` `{kind, id, display_name}` nennt, woher der Aufruf kommt (deine Automatisierung): Es wird mit dem Eintrag protokolliert, und der Verlauf zeigt es als Untertitel des Agents ([REST](/docs/entwickler/rest)). `Refusal` = `{code, detail, next_step?}`. Jeder Aufruf durchläuft die Freigaberichtlinie des Agents und landet im Command-Log wie ein Aufruf über REST oder MCP.

Der Agent handelt für ein Konto: `on_behalf_of` von `AgentToolbox` und `RuntimeConsumer` (im Actor `Agent {id, on_behalf_of}`). Jeder Aufruf hat genau die Rechte dieses Kontos auf dem Mandanten, wie ein Schlüssel, den es angelegt hat: die des Inhabers sind unbeschränkt; die eines Teammitglieds sind die seines Zugriffs, „Sieht Lohn“ eingeschlossen (Lohn-Queries abgelehnt, Lohnzeilen auf jeder Oberfläche verborgen); auf einem Mandanten, zu dem das Konto keinen Zugang hat, ist jeder Aufruf `not_found`. Setz es auf die Person, für die der Lauf arbeitet (die gefragt hat, oder die einen geplanten Lauf eingerichtet hat). Ohne (`None`) hat der Agent die Standardrechte eines Teammitglieds ohne „Sieht Lohn“ und liest nie Lohn. Eine Regel oder ein Webhook, den der Agent anlegt, handelt innerhalb der Rechte desselben Kontos.

`without_payroll` (an `AgentToolbox`, `RuntimeConsumer` und im Actor) nimmt diesen Rechten „Sieht Lohn“ und ändert sonst nichts, auch für den Inhaber: Lohn-Queries werden abgelehnt (`not_allowed`), Lohnzeilen auf jeder Oberfläche verborgen (Queries, Dateien, Exporte, Verlauf, `event.poll`) und Commands, die eine nennen, sind `not_found`, wie für ein Teammitglied ohne das Recht. Setz es für einen Lauf, den keine Person beobachtet und dessen Ergebnisse jedes Mitglied des Mandanten sieht (ein geplanter Lauf für den Inhaber); lass es aus für einen Lauf, den eine Person gestartet hat und selbst liest. Ein solcher Agent legt keine Regel und keinen Webhook an (`not_allowed`): Sie würden später mit den vollen Rechten des Kontos handeln. Eine Regel, die eine Person früher angelegt hat, handelt weiter mit den Rechten ihrer Eigentümer, wie sie sind, auch wenn ein Command dieses Agents sie auslöst; der Agent sieht ihr Ergebnis nur über seine eigenen Abfragen, ohne Lohn. Das Command-Log speichert den Schalter mit dem Actor (`"without_payroll": true`), und Wiederholungen sind danach geschlüsselt.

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
            // True for a run no person watches whose results every member sees.
            without_payroll: false,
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

## Verborgene Einträge

Eine Installation kann eigene Commands und Queries vor allen außer den Aufrufern verbergen, die sie wählt: Sie registriert `decuma_commands::HiddenEntries` mit einem `Hidden`-Hook (`hides(name)`, `admits(pool, actor)`). Einem Aufrufer, den der Hook nicht zulässt, auch ohne Anmeldung, antwortet REST auf einen solchen Namen genau wie auf einen Namen, den es nicht gibt, bevor der Body gelesen wird; `/v1/openapi.json` lässt die Einträge weg, und die Hinweise zu einem unbekannten Namen (die Namen desselben Bereichs, der Pfad der anderen Art) nennen nie einen. Die Handler prüfen ihre Rechte weiterhin selbst.

## Eine eigene Oberfläche: die Erweiterung der App

Ein Build mit mehr Crates kann der App Screens hinzufügen, ohne sie zu ändern (ADR 0023, ADR 0063). Der Server nennt in `installation.links.erweiterung` ein ES-Modul; die App importiert es nach dem Start. Sein Default-Export:

```js
export default {
  seiten: [
    // ein Konto-Tab des Inhabers, eine öffentliche Seite ohne Anmeldung
    { pfad: 'konto/beispiel', ort: 'konto', titel: { de: 'Beispiel', en: 'Example' } },
    // der Platz des Composers: anstelle des Composers der Startseite; dazu /startseite/mein/...
    { pfad: 'startseite/mein', ort: 'startseite', titel: { de: 'Feld', en: 'Field' } },
    // ein Eintrag in der Sidebar (auf dem Phone unter Mehr) mit Icon und Zähler
    { pfad: 'werkstatt', ort: 'navigation', titel: { de: 'Werkstatt', en: 'Workshop' }, icon: 'M4 4h16v16H4z',
      zaehler: (k) => k.call('queries', 'example.count', {}).then((r) => r.open),
      visible: (k) => k.angemeldet },
  ],
  // zeichnet die Seite von k.pfad in el; gibt ihr Aufräumen zurück
  zeigen(el, k) { el.textContent = k.pfad },
  // optional: ein Block an einer benannten Stelle eines offenen Screens
  einschub(el, k) {},
}
```

- `k` enthält die Route (`pfad`, `query`), `lang`, den aktiven Mandanten, ob der Aufrufer sein Inhaber ist, `call(kind, name, payload)` für jeden Command und jede Query mit Sitzung und Mandanten-Header, und `go(path)`.
- `zeigen` wird erneut aufgerufen, wenn Route, Sprache oder Mandant wechseln. In `el` lässt sich jedes Framework mounten (ein Svelte-, React- oder reines DOM-Bundle); die Design-Tokens der App (CSS Custom Properties) gelten darin.
- `visible(k)` entscheidet je Aufrufer, ob es eine Seite gibt, etwa nach Feature-Flag oder Recht; ein Fehler blendet sie aus. Was jeder Aufruf darf, entscheidet weiter der Server.
- Ein `navigation`-Eintrag mit `unten: true` steht in der Sidebar unter Konto und auf dem Phone in der Gruppe Konto von Mehr, für jeden Mandanten: für einen Bereich des Accounts statt der Bücher des Mandanten.
- Der Platz des Composers (`ort: startseite`): Auf `/startseite` zeichnet das Modul anstelle des Composers der App (das Feld für Suche und Befehle mit seinem „+“-Menü und den Schnellaktionen); die Kopfzeile (Nächster Schritt, nächste Steuerfrist, Zu erledigen), der Gruß und die Aufgabenkarten bleiben die der App. Jede Route unter dem `pfad` der Seite (etwa `/startseite/mein/42`, ein laufendes Gespräch) ist die ganze Seite des Moduls unter der oberen Leiste der Shell, so dass es seine eigene Eingabe unter seiner eigenen Ansicht andocken kann. Scannen (`/startseite/scannen`) und Zu erledigen (`/startseite/erledigen`) bleiben Seiten der App; das Modul verlinkt sie, wie jede andere Route, mit `k.go(path)`. Ohne eine solche Seite ist der Composer der der App. Eine Route der App wird nie übernommen.
- Für einen Haushalt (Mandant „Privat“) ist die `startseite`-Seite die ganze Startseite: Das Modul zeichnet seine Liste der Gespräche selbst (eine Spalte auf breiten Bildschirmen, unter 1100 px hinter einem Knopf), die App behält das Panel der Einkommensteuererklärung daneben und benennt den Eintrag der Navigation nach dem `titel` der Seite.
- Ereignisse, auf die die App am `window` hört: `decuma-tax-return` (ohne Detail). Eine Seite oder ein Block, der die Einkommensteuererklärung des Haushalts über `call` geändert hat (eine Angabe, einen Schritt), sendet `window.dispatchEvent(new Event('decuma-tax-return'))`; die Startseite liest Schätzung und Schritte neu, ohne Neuladen.
