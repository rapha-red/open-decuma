# SPDX-License-Identifier: Apache-2.0
"""Signs in to a local instance started with `decuma dev --seed muster-gmbh` and prints the
Journal totals of each Mandant:  DECUMA_URL=http://127.0.0.1:<port> python3 examples/muster.py"""

import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # run from a checkout without installing
from decuma import Decuma  # noqa: E402

d = Decuma(os.environ.get("DECUMA_URL", "http://127.0.0.1:8080"))
d.token = d.sitzung_anmelden({"email": "erika.muster@example.com", "passwort": "muster-passwort-2026"})["token"]
for m in d.mandant_liste()["zeilen"]:
    d.mandant = m["mandant_id"]
    j = d.journal_liste()
    print(f"{m['anzeigename']}: {j['gesamt']} Buchungen, Soll {j['soll']} Haben {j['haben']}")
