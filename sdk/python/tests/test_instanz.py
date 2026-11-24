# SPDX-License-Identifier: Apache-2.0
"""Against a running instance with the Muster GmbH seed (scripts/sdk.sh test starts one):
DECUMA_URL=... python3 -m unittest discover -s tests"""

import os
import unittest

from decuma import Decuma, Problem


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


if __name__ == "__main__":
    unittest.main()
