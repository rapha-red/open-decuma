# SPDX-License-Identifier: Apache-2.0
"""Events by polling, for a harness without a webhook URL, against a local instance started with
`decuma dev --seed muster-gmbh` (it prints `address` and `api-key`):

    DECUMA_URL=http://127.0.0.1:<port> DECUMA_API_KEY=<api-key> python3 examples/ereignisse.py

It reads the Events of the key's Mandant page by page after a cursor (ereignis.abrufen), each with
the body a webhook receives, and stops when nothing more is waiting. A real harness stores the
cursor after each page and sleeps instead of stopping."""

import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # run from a checkout without installing
from decuma import Decuma  # noqa: E402

if not os.environ.get("DECUMA_API_KEY"):
    sys.exit("DECUMA_API_KEY: the api-key line of `decuma dev --seed muster-gmbh`")
d = Decuma.from_env()

cursor, gesehen = 0, []
while True:
    antwort = d.ereignis_abrufen({"nach": cursor, "anzahl": 10})
    for e in antwort["ereignisse"]:
        gesehen.append(e["id"])  # route on e["typ"]; deduplicate on e["id"] (at least once)
    cursor = antwort["cursor"]  # store it here, so a restart goes on where it stopped
    if not antwort["mehr"]:
        break  # a harness sleeps here and asks again

assert gesehen and len(gesehen) == len(set(gesehen)), gesehen
assert d.ereignis_abrufen({"nach": cursor})["ereignisse"] == [], "nothing new after the cursor"
print(f"{len(gesehen)} Events, cursor {cursor}")
print("ereignisse example: ok")
