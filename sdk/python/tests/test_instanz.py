# SPDX-License-Identifier: Apache-2.0
"""Against a running instance with the Muster GmbH seed (scripts/sdk.sh test starts one):
DECUMA_URL=... python3 -m unittest discover -s tests"""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from decuma import Decuma, Problem, webhook_pruefen


class Instanz(unittest.TestCase):
    def test_anmelden_lesen_und_problem(self):
        d = Decuma(os.environ["DECUMA_URL"])
        with self.assertRaises(Problem) as p:
            d.mandant_liste()
        self.assertEqual((p.exception.code, p.exception.status), ("not_authenticated", 401))
        d.token = d.sitzung_anmelden({"email": "erika.muster@example.com", "passwort": "muster-passwort-2026"})["token"]
        muster = next(m for m in d.mandant_liste()["zeilen"] if m["anzeigename"] == "Muster GmbH")
        d.mandant = muster["mandant_id"]
        journal = d.journal_liste()
        self.assertGreater(journal["gesamt"], 0)
        self.assertEqual(journal["soll"], journal["haben"])

    def test_hilfen_der_kerne(self):
        d = Decuma(os.environ["DECUMA_URL"]).anmelden("erika.muster@example.com", "muster-passwort-2026")
        d.mandant = d.mandant_liste()["zeilen"][0]["mandant_id"]
        # Paging: small pages give every row once, in the order of one big page.
        alle = d.journal_liste({"pro_seite": 500})
        nummern = [b["nummer"] for b in d.zeilen("journal.liste", {"pro_seite": 7})]
        self.assertEqual(nummern, [b["nummer"] for b in alle["zeilen"]])
        self.assertEqual(len(nummern), alle["gesamt"])
        # A file by its path: stored unchanged, the media type from the extension.
        with tempfile.TemporaryDirectory() as ordner:
            datei = Path(ordner) / "beleg.pdf"
            datei.write_bytes(b"%PDF-1.4\nsynthetic\n")
            hash_ = d.hochladen_pfad(datei)["hash"]
            self.assertEqual(d.datei(hash_), datei.read_bytes())
            with self.assertRaises(ValueError):
                d.hochladen_pfad(Path(ordner) / "beleg.xyz")

    def test_webhook_pruefen(self):
        # t=1700000000 and the HMAC-SHA256 of "<t>.<body>" under the secret, computed with openssl.
        body = (
            b'{"id":"6f1c2f0e-3f0a-4a5e-9d56-0a1a2b3c4d5e","typ":"lesung.verbrauch",'
            b'"at":"2026-01-20T10:00:00Z","daten":{"seiten":3}}'
        )
        kopf = "t=1700000000,v1=d3dce255bccbe67fb18c15621146ae58d854d91b4a822c6f9c7fd843819e2037"
        ereignis = webhook_pruefen("whsec_test", kopf, body, jetzt=1700000100)
        self.assertEqual((ereignis["typ"], ereignis["daten"]), ("lesung.verbrauch", {"seiten": 3}))
        for geheimnis, kopf_, body_, jetzt in [
            ("whsec_anders", kopf, body, 1700000100),  # wrong secret
            ("whsec_test", kopf, body + b" ", 1700000100),  # body changed
            ("whsec_test", kopf, body, 1700000301),  # replay: older than 5 minutes
            ("whsec_test", "v1=00", body, 1700000100),  # unreadable header
        ]:
            with self.assertRaises(ValueError):
                webhook_pruefen(geheimnis, kopf_, body_, jetzt=jetzt)

    def test_agent_beispiel(self):
        # The example is part of the SDK's contract: it signs in as the Inhaber, runs the loop with the
        # key of the seed and asserts its own outcomes (a refusal, an execution, a stop at needs_human).
        beispiel = Path(__file__).resolve().parent.parent / "examples" / "agent.py"
        lauf = subprocess.run([sys.executable, str(beispiel)], capture_output=True, text=True, env=os.environ)
        self.assertEqual(lauf.returncode, 0, lauf.stdout + lauf.stderr)
        self.assertIn("agent example: ok", lauf.stdout)

    def test_ereignisse_beispiel(self):
        # The polling loop of docs/sdk.md: every Event once, then nothing new after the cursor.
        beispiel = Path(__file__).resolve().parent.parent / "examples" / "ereignisse.py"
        lauf = subprocess.run([sys.executable, str(beispiel)], capture_output=True, text=True, env=os.environ)
        self.assertEqual(lauf.returncode, 0, lauf.stdout + lauf.stderr)
        self.assertIn("ereignisse example: ok", lauf.stdout)


if __name__ == "__main__":
    unittest.main()
