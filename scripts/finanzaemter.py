#!/usr/bin/env python3
"""Writes the rule data of the Finanzämter supported by ELSTER (number and name).

Reads the standalone ELSTER download "Finanzamtsdaten.xlsx" (a path or its URL; one sheet per Land
and per Land's test Finanzämter, columns Finanzamtsnummer, Finanzamtsname, ÄnderungsInformationen;
the sheet "Allg. Information" names the data date) and writes
regelwerk/verwaltung-finanzaemter-<data date>.toml with number and name only, test Finanzämter
marked. kb legal/oeffentliche-daten-und-nutzungsrechte.md: allowed with source and data date, only
these two columns, from this standalone download, never from the ERiC package.

    python3 -I scripts/finanzaemter.py [file.xlsx | URL] [--abgerufen YYYY-MM-DD]

Without an argument it fetches the URL below. Run it by hand when ELSTER publishes a new list.
"""

import datetime
import io
import json
import pathlib
import re
import sys
import urllib.request
import zipfile

URL = "https://download.elster.de/download/schnittstellen/Finanzamtsdaten.xlsx"
NS = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"


def lesen(daten: bytes):
    """(data date, the data-date sentence, [(number, name, test)]) from the xlsx bytes."""
    import xml.etree.ElementTree as ET

    z = zipfile.ZipFile(io.BytesIO(daten))
    texte = ["".join(t.text or "" for t in si.iter(NS + "t")) for si in ET.fromstring(z.read("xl/sharedStrings.xml")).iter(NS + "si")]
    namen = [s.get("name") for s in ET.fromstring(z.read("xl/workbook.xml")).iter(NS + "sheet")]
    eintraege, stand, satz = {}, None, None
    for i, blatt in enumerate(namen, 1):
        zeilen = []
        for row in ET.fromstring(z.read(f"xl/worksheets/sheet{i}.xml")).iter(NS + "row"):
            zellen = {}
            for c in row.iter(NS + "c"):
                v = c.find(NS + "v")
                if v is not None:
                    zellen[re.sub(r"\d", "", c.get("r"))] = texte[int(v.text)] if c.get("t") == "s" else v.text
            zeilen.append(zellen)
        if blatt == "Allg. Information":
            for zl in zeilen:
                m = re.search(r"Daten vom (\d\d)\.(\d\d)\.(\d{4})\s*\((GEMFA[^)]*)\)", zl.get("A", ""))
                if m and stand is None:
                    stand, satz = datetime.date(int(m[3]), int(m[2]), int(m[1])), m[4].strip().rstrip(".")
            continue
        test = blatt.startswith("Test ")
        for zl in zeilen[1:]:
            nr, name, info = zl.get("A", ""), zl.get("B", ""), zl.get("C", "")
            # The former version of a changed entry and a deleted one are not in the list.
            if not re.fullmatch(r"\d{4}", nr) or info in ("GELOESCHT", "GEAENDERT_ALTE_VERSION"):
                continue
            eintraege[nr] = (nr, name.strip(), test)
    if stand is None:
        sys.exit("no data date in the sheet 'Allg. Information'")
    return stand, satz, sorted(eintraege.values())


def schreiben(stand, satz, eintraege, abgerufen) -> str:
    q = lambda s: json.dumps(s, ensure_ascii=False)
    out = [
        "# The Finanzämter supported by ELSTER: Bundesfinanzamtsnummer (`schluessel`) and name in the exact",
        "# wording (`name`), test Finanzämter marked (`test`). Written by scripts/finanzaemter.py from the",
        "# standalone ELSTER download Finanzamtsdaten.xlsx, only number and name;",
        f"# data date: {satz} (Stand {stand.strftime('%d.%m.%Y')}).",
        "# kb foundation/steuernummer-elster-format.md (Kapitel 5 of the source: the Bundesfinanzamtsnummer",
        "# is in this list or the list of test Finanzämter); kb legal/oeffentliche-daten-und-nutzungsrechte.md;",
        "# read by decuma-mandant::steuernummer.",
        'art = "verwaltung"',
        'kennung = "finanzaemter"',
        f"gueltig_ab = {stand.isoformat()}",
        "",
        "[quelle]",
        f"url = {q(URL)}",
        f"abgerufen_am = {abgerufen}",
        "",
        "[verifikation]",
        "quelle = true",
        "zweite_ableitung = false",
        "golden_tests = true",
    ]
    for nr, name, test in eintraege:
        out += ["", "[[eintrag]]", f"schluessel = {q(nr)}", f"name = {q(name)}"]
        if test:
            out.append("test = true")
    return "\n".join(out) + "\n"


def main():
    args = sys.argv[1:]
    abgerufen = datetime.date.today().isoformat()
    if "--abgerufen" in args:
        i = args.index("--abgerufen")
        abgerufen = args[i + 1]
        del args[i : i + 2]
    quelle = args[0] if args else URL
    if quelle.startswith("https://"):
        with urllib.request.urlopen(quelle, timeout=60) as r:
            daten = r.read()
    else:
        daten = pathlib.Path(quelle).read_bytes()
    stand, satz, eintraege = lesen(daten)
    ziel = pathlib.Path(__file__).resolve().parent.parent / "regelwerk" / f"verwaltung-finanzaemter-{stand.isoformat()}.toml"
    ziel.write_text(schreiben(stand, satz, eintraege, abgerufen), encoding="utf-8")
    print(f"{ziel.name}: {len(eintraege)} Finanzämter ({sum(e[2] for e in eintraege)} test), data date {stand}")


if __name__ == "__main__":
    main()
