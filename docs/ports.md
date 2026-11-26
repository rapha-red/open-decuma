# Plugging in your own provider

OpenDecuma ships no AI feature: no model provider, no prompts, no agent, no chat (ADR 0049). It ships the toolbox to build them: ports with typed request and result schemas, the Events of the outbox and webhooks, the tool catalogue with dry run and Freigaberichtlinie (docs/sdk.md), deterministic fakes for tests and `decuma dev`, and the SDKs. Without a provider every core workflow works by hand: a Beleg is stored unread and captured by typing its lines, a Kategorie is chosen by the person or a Kontierungsregel.

Which model, endpoint, instructions and threshold you use is yours. Everything you send a provider leaves the installation: Belege, their content and the facts of a question go wherever your implementation sends them.

There are two ways in. Both see the same Commands, the same Freigaberichtlinie and the same Command-Log.

## The ports

| Port (trait in `decuma_ports`) | Service you register | Asked when | Answer |
|---|---|---|---|
| `Lesen::lesen(&[Seite])` | `Lesung(Arc<dyn Lesen>)` | inside `beleg.einliefern`, once per Beleg | `Lesergebnis { felder, verbrauch }`: `felder` in the shape of `Belegdaten.felder` (docs/app-contract.md), each field `{wert, zustand}` with `zustand` `gelesen` or `bitte_pruefen`; `None` when nothing was read |
| `Entscheiden::entscheiden(&Frage)` | `Entscheidung { port, schwelle }` | after the Regeln on `vorgang.bereit`, when a read line has no Kategorie and no Kontierungsregel acted (ADR 0045) | `Antwort { wahrscheinlichkeiten, verbrauch }`: a probability per option of `Frage.optionen`, 0 to 1 |
| `HinweisQuelle::hinweise(jahr, angaben, &[Seite])` | `Hinweisquelle(Arc<dyn HinweisQuelle>)` | `hinweis.aus_beleg` | `Vec<HinweisVorschlag>`: title, norm and the proposed Angabe; the effect in euro is computed by the engine |

The guarantees stay above the port, whatever you implement:

- A provider never books. A reading becomes a Vorschlag the person confirms; a decision becomes a Vorschlag only when the most probable option of the closed set reaches your `schwelle`, else a Rückfrage (`kategorie_waehlen`) with the same options. An option outside the set is ignored; there is no default answer.
- An `Err`, or an answer that is not Belegdaten, leaves the Beleg stored unread with the warning `nicht_gelesen`, exactly as without a provider.
- `verbrauch` (`Verbrauch { einheiten, kosten, modell }`, your provider's own count) becomes the Event `lesung.verbrauch` or `entscheidung.verbrauch`, so you meter from the outbox exactly once.
- Without a registered decision port its consumer does not exist: nothing is asked, nothing changes.

## Way 1: implement the trait (in process)

Build a binary that compiles the open crates together with your crate (ADR 0008: composition at compile time, no plugin loading) and register your implementation on the installation before it serves:

```rust
use std::sync::Arc;
use decuma_ports::{Antwort, BoxFuture, Entscheiden, Entscheidung, Frage, Lesen, Lesergebnis, Lesung, Seite};

struct MyReader;

impl Lesen for MyReader {
    fn lesen<'a>(&'a self, seiten: &'a [Seite]) -> BoxFuture<'a, Result<Lesergebnis, String>> {
        Box::pin(async move {
            // Your provider: seiten[i].inhalt (bytes), .medientyp, .hash.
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

// After decuma_server::App::open(..), before decuma_server::serve(..):
let services = (*app.exec.services)
    .clone()
    .with(Lesung(Arc::new(MyReader)))
    .with(Entscheidung { port: Arc::new(MyDecider), schwelle: MY_THRESHOLD });
app.exec.services = Arc::new(services);
```

Test against the fakes first: `App::mit_lesung_fake()`, `App::mit_entscheidung_fake(schwelle)` and `App::mit_hinweisquelle_fake()` give you the same flow with answers you set (`LesungFake::setzen`, `EntscheidungFake::setzen` or `danach`). Under `decuma dev`, `DECUMA_LESUNG=fake` answers what `PUT /dev/lesung/{hash}` set, `DECUMA_ENTSCHEIDUNG=fake` registers a decision port that answers nothing (every question becomes the Rückfrage), and `DECUMA_HINWEISQUELLE=fake` answers what `PUT /dev/hinweisquelle/{hash}` set. Outside `dev` these values stop the start.

## Way 2: an external service on the SDK (out of process)

A separate program with an API-Schlüssel does what a person would do in the app, through the same Commands (docs/sdk.md). It needs no Rust and no rebuild:

1. Find work: `eingang.liste` with `zustand` `neu` (stored unread), or the Events `vorgang.bereit` and `rueckfrage.geoeffnet` by webhook or `ereignis.holen`.
2. Read the pages: `beleg.lesen` for the page hashes (`seiten[].hash`), `datei(hash)` for the bytes.
3. Write the result as a Command with a Begründung: `belegdaten.korrigieren` with the values you read (a new Belegdaten record; the earlier stays readable), or `rueckfrage.beantworten` with one of the Rückfrage's `antworten`.
4. Dry-run first with `befehl.pruefen`; whatever the Freigaberichtlinie of the key does not allow alone waits for a person.

```python
from decuma import Decuma

d = Decuma.from_env()  # DECUMA_URL, DECUMA_API_KEY

def read(pages: list[bytes]) -> dict:
    raise NotImplementedError("your provider: return BelegdatenEingabe")

for zeile in d.zeilen("eingang.liste", {"filter": {"zustand": ["neu"]}}):
    for beleg_id in zeile["beleg_ids"]:
        beleg = d.query("beleg.lesen", {"beleg_id": beleg_id})
        pages = [d.datei(s["hash"]) for s in beleg["seiten"]]
        d.command("belegdaten.korrigieren", {"beleg_id": beleg_id, "belegdaten": read(pages)},
                  begruendung="read by my provider")
```

The field names of the list and the Beleg are in `openapi/openapi.json` and the SDK types; meter your provider on your side.
