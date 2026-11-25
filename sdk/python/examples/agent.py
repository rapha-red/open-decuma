# SPDX-License-Identifier: Apache-2.0
"""An agent loop on the command layer, against a local instance started with
`decuma dev --seed muster-gmbh` (it prints `address` and `api-key`):

    DECUMA_URL=http://127.0.0.1:<port> DECUMA_API_KEY=<api-key> python3 examples/agent.py

The loop lists its tools (zugang.werkzeuge), asks the instance whether a proposed Command would
execute (befehl.pruefen), executes it with a Begründung and an idempotency key, and stops where a
human has to decide (needs_human). Where the proposals come from (a model, a script) is not the
point: here they are a fixed list."""

import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # run from a checkout without installing
from decuma import Decuma, Problem  # noqa: E402

url = os.environ.get("DECUMA_URL", "http://127.0.0.1:8080")
if not os.environ.get("DECUMA_API_KEY"):
    sys.exit("DECUMA_API_KEY: the api-key line of `decuma dev --seed muster-gmbh`")

# The Inhaber (a person, signed in) decides what the key may do alone: bookings up to 1000.00.
inhaber = Decuma(url).anmelden("erika.muster@example.com", "muster-passwort-2026")  # leakguard: allow (password of the synthetic seed)
inhaber.mandant = inhaber.mandant_liste()["zeilen"][0]["mandant_id"]
inhaber.freigaberichtlinie_zelle_setzen(
    {"freigabeklasse": "ledger_write", "spalte": "api_schluessel", "entscheidung": "darf_allein", "bis_betrag": "1000.00"}
)


def umbuchung(betrag: str, **extra) -> dict:
    return {
        "datum": "2026-01-20",
        "text": "Wechselgeld in die Kasse",
        "zeilen": [
            {"konto": "1600", "seite": "soll", "betrag": betrag},
            {"konto": "1800", "seite": "haben", "betrag": betrag},
        ],
        "eigenbeleg": {"begruendung": "Umbuchung zwischen eigenen Konten, kein fremder Beleg", "empfaenger": "Kasse", "zweck": "Wechselgeld"},
        **extra,
    }


# What a model would propose: Command, payload, why.
vorschlaege = [
    ("buchung.buchen", {"text": "ohne Zeilen"}, "Ein Fehler im Vorschlag"),
    ("buchung.buchen", umbuchung("200.00"), "Wechselgeld fuer die Kasse"),
    ("buchung.buchen", umbuchung("5000.00"), "Grosse Umbuchung"),
    ("buchung.buchen", umbuchung("50.00"), "Wird nicht mehr erreicht"),
]

agent = Decuma.from_env()  # the API-Schluessel is bound to one Mandant; no Decuma-Mandant needed
werkzeuge = {w["name"]: w for w in agent.zugang_werkzeuge()}
print(f"{len(werkzeuge)} tools; buchung.buchen: {werkzeuge['buchung.buchen']['freigabeklasse']}, Begruendung required: {werkzeuge['buchung.buchen']['begruendung_pflicht']}")

ausgang = []
for befehl, payload, begruendung in vorschlaege:
    if befehl not in werkzeuge:
        ausgang.append("kein_werkzeug")
        continue
    pruefung = agent.befehl_pruefen({"befehl": befehl, "payload": payload, "begruendung": begruendung})
    if pruefung["ergebnis"] == "braucht_menschen":
        print(f"stop: {befehl} needs a human: {pruefung['next_step']}")
        ausgang.append("braucht_menschen")
        break  # hand over; do not retry, do not look for another way
    if pruefung["ergebnis"] == "abgelehnt":
        print(f"refused: {pruefung['code']}: {pruefung['detail']} ({pruefung['next_step']})")  # a model reads this and proposes again
        ausgang.append("abgelehnt")
        continue
    try:
        # The same key repeats safely: a retry after a lost answer returns this result, books nothing twice.
        ergebnis = agent.command(befehl, payload, begruendung=begruendung, idempotency_key="agent-beispiel-" + payload["zeilen"][0]["betrag"])
    except Problem as p:  # the handler's own refusals show only on execution
        if p.needs_human:
            ausgang.append("braucht_menschen")
            break
        ausgang.append(p.code)
        continue
    print(f"done: {befehl} -> Buchung {ergebnis['nummer']}")
    ausgang.append("ausgefuehrt")

assert ausgang == ["abgelehnt", "ausgefuehrt", "braucht_menschen"], ausgang
# The Journal is the independent witness: exactly one Buchung more (a second run books none).
buchungen = [b for b in agent.zeilen("journal.liste", {"text": "Wechselgeld in die Kasse"}) if b["datum"] == "2026-01-20"]
assert len(buchungen) == 1, buchungen
print("agent example: ok")
