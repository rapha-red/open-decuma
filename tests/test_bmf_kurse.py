"""scripts/bmf-kurse.py against the oracle of kb umsatzsteuer/waehrungsumrechnung.md: the table of
all 29 currencies, January to October 2026 (tests/fixtures/bmf-kurse/kb-tabelle-2026.md). A CSV in
the layout of the BMF data portal (semicolon, ISO-8859-1, cells "1,1202 USD", footnotes with the
BMF-Schreiben) is written from the table, read back, and the rule data of the build must equal it."""

import importlib.util
import pathlib
import re
import tempfile
import tomllib
import unittest

WURZEL = pathlib.Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("bmf_kurse", WURZEL / "scripts" / "bmf-kurse.py")
bmf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bmf)

GZ = ["002", "017", "032", "047", "062", "079", "095", "112", "128", "143"]
TAGE = ["2. Februar", "2. März", "1. April", "4. Mai", "1. Juni", "1. Juli", "3. August", "1. September", "1. Oktober", "2. November"]


def kb_tabelle():
    t = {}
    for z in (WURZEL / "tests/fixtures/bmf-kurse/kb-tabelle-2026.md").read_text().splitlines():
        teile = [x.strip() for x in z.strip("|").split("|")]
        if len(teile) == 12 and re.fullmatch(r"[A-Z]{3}", teile[1]):
            t[teile[1]] = (teile[0], teile[2:])
    return t


def csv(t):
    zeilen = ["Monatlich fortgeschriebene Übersicht der Umsatzsteuer-Umrechnungskurse 2026 (Euro-Referenzkurse);;;;;;;;;;;;;",
              "Land;Währung;Januar[1];Februar [2];März [3];April [4];Mai [5];Juni [6];Juli [7];August [8];September [9];Oktober [10];November [11];Dezember [12]"]
    for code, (land, werte) in t.items():
        zeilen.append(";".join([land, "1 Euro"] + [f"{w} {code}" for w in werte] + ["", ""]))
    zeilen.append("Russland;1 Euro;;;;;;;;;;;;")
    zeilen += [f"[{i + 1}] entsprechend BMF-Schreiben vom {d} 2026 - III C 3 - S 7329/00014/008/{g} (COO.0);;;;;;;;;;;;;" for i, (d, g) in enumerate(zip(TAGE, GZ))]
    return "\n".join(zeilen)


def deutsch(w):
    return w.replace(".", "").replace(",", ".")


class BmfKurse(unittest.TestCase):
    def test_csv_wie_die_kb_tabelle(self):
        t = kb_tabelle()
        self.assertEqual(len(t), 29)
        jahr, kurse, stellen = bmf.lesen(csv(t).encode("iso-8859-1").decode("iso-8859-1"))
        self.assertEqual(jahr, 2026)
        self.assertEqual({c: v for c, v in kurse.items()}, {c: [deutsch(w) for w in werte] for c, (_, werte) in t.items()})
        self.assertEqual(stellen[10], "BMF-Schreiben vom 2. November 2026, III C 3 - S 7329/00014/008/143")
        with tempfile.TemporaryDirectory() as d:
            ziel = pathlib.Path(d)
            self.assertEqual(bmf.neue_monate(ziel, 2026, 10)[-1], "2026-10")
            bmf.schreiben(jahr, kurse, stellen, "https://example.org/kurse.csv", "2026-11-24", ziel)
            self.assertEqual(bmf.neue_monate(ziel, 2026, 10), [])

    def test_regelwerk_wie_die_kb_tabelle(self):
        t = kb_tabelle()
        datei = WURZEL / "regelwerk" / "kurs-bmf_2026_10-2026-01-01.toml"
        eintraege = tomllib.loads(datei.read_text())["eintrag"]
        ist = {(e["waehrung"], e["month"]): e["exchange_rate"] for e in eintraege}
        soll = {(c, f"2026-{m + 1:02d}"): deutsch(w) for c, (_, werte) in t.items() for m, w in enumerate(werte)}
        self.assertEqual(ist, soll)


if __name__ == "__main__":
    unittest.main()
