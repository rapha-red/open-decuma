"""scripts/bmf-kurse.py against the USD table of kb umsatzsteuer/waehrungsumrechnung.md (2026,
January to October): the text below is written fresh in the layout pypdf extracts from the BMF
overview (country, "1 Euro", then rate and code per month; footnotes with the BMF-Schreiben)."""

import importlib.util
import pathlib
import tempfile
import unittest

WURZEL = pathlib.Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("bmf_kurse", WURZEL / "scripts" / "bmf-kurse.py")
bmf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bmf)

# kb umsatzsteuer/waehrungsumrechnung.md, table "USD-Kurse 2026".
KB_USD = ["1.1738", "1.1824", "1.1558", "1.1706", "1.1673", "1.1518", "1.1417", "1.1593", "1.1513", "1.1202"]
GZ = ["002", "017", "032", "047", "062", "079", "095", "112", "128", "143"]
TAGE = ["2. Februar", "2. März", "1. April", "4. Mai", "1. Juni", "1. Juli", "3. August", "1. September", "1. Oktober", "2. November"]


def text():
    usd = " \n".join(f"{k.replace('.', ',')} \nUSD" for k in KB_USD)
    idr = " \n".join("19.757,02 \nIDR" for _ in KB_USD)
    fuss = "\n".join(
        f"{i + 1}  entsprechend BMF-Schreiben vom {t} 2026 - III C 3 - S 7329/00014/008/{g} (COO.0) - "
        for i, (t, g) in enumerate(zip(TAGE, GZ))
    )
    return (
        "Monatlich fortgeschriebene Übersicht 2026 \nUmsatzsteuer-Umrechnungskurse \n"
        f"Indonesien 1 Euro {idr} \n  \nRussland1 1 Euro    \nUSA 1 Euro {usd} \n  \n"
        f"Abruf als Datensatz im Datenportal: https://example.org/datenportal \n{fuss}\n"
    )


class BmfKurse(unittest.TestCase):
    def test_usd_wie_in_der_kb(self):
        jahr, kurse, stellen = bmf.lesen(text())
        self.assertEqual(jahr, 2026)
        self.assertEqual(kurse["USD"], KB_USD)
        self.assertEqual(kurse["IDR"][0], "19757.02")
        self.assertNotIn("RUB", kurse)
        self.assertEqual(stellen[10], "BMF-Schreiben vom 2. November 2026, III C 3 - S 7329/00014/008/143")
        with tempfile.TemporaryDirectory() as d:
            ziel = pathlib.Path(d)
            self.assertEqual(bmf.neue_monate(ziel, 2026, 10)[-1], "2026-10")
            datei = bmf.schreiben(jahr, kurse, stellen, "https://example.org/uebersicht.pdf", "2026-11-24", ziel)
            t = datei.read_text()
            self.assertIn('schluessel = "USD-2026-10"\nwaehrung = "USD"\nmonat = "2026-10"\nkurs = "1.1202"', t)
            self.assertEqual(bmf.neue_monate(ziel, 2026, 10), [])


if __name__ == "__main__":
    unittest.main()
