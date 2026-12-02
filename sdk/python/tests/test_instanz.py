# SPDX-License-Identifier: Apache-2.0
"""Against a running instance with the Muster GmbH seed (scripts/sdk.sh test starts one):
DECUMA_URL=... python3 -m unittest discover -s tests"""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from decuma import Decuma, Problem, verify_webhook


class Instanz(unittest.TestCase):
    def test_anmelden_lesen_und_problem(self):
        d = Decuma(os.environ["DECUMA_URL"])
        with self.assertRaises(Problem) as p:
            d.mandant_list()
        self.assertEqual((p.exception.code, p.exception.status), ("not_authenticated", 401))
        d.token = d.session_sign_in({"email": "erika.muster@example.com", "password": "muster-passwort-2026"})["token"]
        muster = next(m for m in d.mandant_list()["rows"] if m["display_name"] == "Muster GmbH")
        d.mandant = muster["mandant_id"]
        journal = d.journal_list()
        self.assertGreater(journal["total"], 0)
        self.assertEqual(journal["soll"], journal["haben"])

    def test_hilfen_der_kerne(self):
        d = Decuma(os.environ["DECUMA_URL"]).sign_in("erika.muster@example.com", "muster-passwort-2026")
        d.mandant = d.mandant_list()["rows"][0]["mandant_id"]
        # Paging: small pages give every row once, in the order of one big page.
        alle = d.journal_list({"per_page": 500})
        nummern = [b["number"] for b in d.rows("journal.list", {"per_page": 7})]
        self.assertEqual(nummern, [b["number"] for b in alle["rows"]])
        self.assertEqual(len(nummern), alle["total"])
        # A file by its path: stored unchanged, the media type from the extension.
        with tempfile.TemporaryDirectory() as ordner:
            datei = Path(ordner) / "beleg.pdf"
            datei.write_bytes(b"%PDF-1.4\nsynthetic\n")
            hash_ = d.upload_path(datei)["hash"]
            self.assertEqual(d.file(hash_), datei.read_bytes())
            with self.assertRaises(ValueError):
                d.upload_path(Path(ordner) / "beleg.xyz")

    def test_webhook_pruefen(self):
        # t=1700000000 and the HMAC-SHA256 of "<t>.<body>" under the secret, computed with openssl.
        body = (
            b'{"id":"6f1c2f0e-3f0a-4a5e-9d56-0a1a2b3c4d5e","type":"reading.usage",'
            b'"at":"2026-01-20T10:00:00Z","data":{"pages":3}}'
        )
        kopf = "t=1700000000,v1=2fb4e2122e83d6415456e33189b9f9cb80f798f3b97bab6c5f718e80bb1c035a"
        ereignis = verify_webhook("whsec_test", kopf, body, now=1700000100)
        self.assertEqual((ereignis["type"], ereignis["data"]), ("reading.usage", {"pages": 3}))
        for secret, kopf_, body_, now in [
            ("whsec_anders", kopf, body, 1700000100),  # wrong secret
            ("whsec_test", kopf, body + b" ", 1700000100),  # body changed
            ("whsec_test", kopf, body, 1700000301),  # replay: older than 5 minutes
            ("whsec_test", "v1=00", body, 1700000100),  # unreadable header
        ]:
            with self.assertRaises(ValueError):
                verify_webhook(secret, kopf_, body_, now=now)

    def test_agent_beispiel(self):
        # The example is part of the SDK's contract: it signs in as the Inhaber, runs the loop with the
        # key of the seed and asserts its own outcomes (a refusal, an execution, a stop at needs_human).
        beispiel = Path(__file__).resolve().parent.parent / "examples" / "agent.py"
        lauf = subprocess.run([sys.executable, str(beispiel)], capture_output=True, text=True, env=os.environ)
        self.assertEqual(lauf.returncode, 0, lauf.stdout + lauf.stderr)
        self.assertIn("agent example: ok", lauf.stdout)

    def test_ereignisse_beispiel(self):
        # The polling loop of https://decuma.de/en/docs/developers/sdks: every Event once, then nothing new after the cursor.
        beispiel = Path(__file__).resolve().parent.parent / "examples" / "ereignisse.py"
        lauf = subprocess.run([sys.executable, str(beispiel)], capture_output=True, text=True, env=os.environ)
        self.assertEqual(lauf.returncode, 0, lauf.stdout + lauf.stderr)
        self.assertIn("ereignisse example: ok", lauf.stdout)


if __name__ == "__main__":
    unittest.main()
