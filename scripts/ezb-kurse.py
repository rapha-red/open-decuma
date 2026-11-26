#!/usr/bin/env python3
"""Writes the rule data of the euro foreign exchange reference rates of the ECB (Books 6).

Reads the ECB's historical file `eurofxref-hist.zip` (or the CSV inside it; a path or the URL
https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist.zip) and writes
regelwerk/kurs-ezb_<yyyy>_<mm>_<dd>-<yyyy>-01-01.toml with every day of the year from its first
publication up to the last one in the file: per entry the day and the rates (units of the
currency per euro, four or more digits as published). A bank account kept in another currency
converts each line with the rate of its booking day, or of the last day published before it (kb
umsatzsteuer/waehrungsumrechnung.md, "Bankkonto in fremder Währung", Regel Nr. 3). Run by hand;
every run is a new version (kennung by its last day), the newest one is read. Never called by a
test or at run time.

    python3 scripts/ezb-kurse.py <zip | csv | URL> [--year 2026] [--abgerufen YYYY-MM-DD]
"""

import csv
import datetime
import io
import pathlib
import sys
import urllib.request
import zipfile

URL = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist.zip"
QUELLE = "https://www.ecb.europa.eu/stats/policy_and_exchange_rates/euro_reference_exchange_rates/html/index.en.html"


def lesen(quelle: str) -> str:
    daten = urllib.request.urlopen(quelle).read() if quelle.startswith("https://") else pathlib.Path(quelle).read_bytes()
    if daten[:2] == b"PK":
        z = zipfile.ZipFile(io.BytesIO(daten))
        return z.read(z.namelist()[0]).decode()
    return daten.decode()


def main():
    args = sys.argv[1:]
    if not args:
        sys.exit(__doc__)
    jahr = int(args[args.index("--year") + 1]) if "--year" in args else datetime.date.today().year
    abgerufen = args[args.index("--abgerufen") + 1] if "--abgerufen" in args else datetime.date.today().isoformat()
    zeilen = list(csv.reader(io.StringIO(lesen(args[0]))))
    kopf = [k.strip() for k in zeilen[0]]
    if kopf[0] != "Date":
        sys.exit("not the ECB file of the reference rates: the first column is not Date")
    tage = []
    for z in zeilen[1:]:
        if not z or not z[0].startswith(str(jahr)):
            continue
        kurse = {w: x.strip() for w, x in zip(kopf[1:], z[1:]) if w and x.strip() not in ("", "N/A")}
        tage.append((z[0], kurse))
    if not tage:
        sys.exit(f"no day of {jahr} in the file")
    tage.sort()
    letzter = tage[-1][0]
    kennung = "ezb_" + letzter.replace("-", "_")
    out = [
        f"# Euro foreign exchange reference rates of the European Central Bank, {jahr}, up to {letzter}: written by",
        "# scripts/ezb-kurse.py from the ECB's historical file (kb umsatzsteuer/waehrungsumrechnung.md, \"Bankkonto in",
        "# fremder Währung\"). Per entry: tag and kurse (units of the currency per euro, as published; euro = amount / kurs).",
        "# A day without an entry (weekend, TARGET closing day) has no rate: the last day before it counts.",
        'art = "kurs"',
        f'kennung = "{kennung}"',
        f"gueltig_ab = {jahr}-01-01",
        "",
        "[quelle]",
        f'url = "{QUELLE}"',
        f"abgerufen_am = {abgerufen}",
        "",
        "[verifikation]",
        "quelle = true # read from the ECB's file by scripts/ezb-kurse.py",
        "zweite_ableitung = false",
        "golden_tests = true",
        "",
    ]
    for tag, kurse in tage:
        out += ["[[eintrag]]", f'schluessel = "{tag}"', f'tag = "{tag}"',
                "kurse = { " + ", ".join(f'{w} = "{x}"' for w, x in sorted(kurse.items())) + " }", ""]
    ziel = pathlib.Path(__file__).resolve().parent.parent / "regelwerk" / f"kurs-{kennung}-{jahr}-01-01.toml"
    ziel.write_text("\n".join(out))
    print(f"{ziel.name}: {len(tage)} days, last {letzter}")


main()
