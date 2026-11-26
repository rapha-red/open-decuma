#!/usr/bin/env python3
"""Writes the rule data of the BMF monthly exchange rates (owner decision D-280, Books 4).

Reads the CSV file of the BMF data portal "Monatlich fortgeschriebene Übersicht der
Umsatzsteuer-Umrechnungskurse <Jahr>" (a path or its URL; semicolon-separated, ISO-8859-1, each cell
"1,1202 USD"; kb umsatzsteuer/waehrungsumrechnung.md, "Amtliche Kurse 2026") and writes regelwerk/kurs-bmf_<jahr>_<mm>-<jahr>-01-01.toml
with every listed currency and month, the BMF-Schreiben of each month (the footnotes of the
overview), the source URL and the retrieval date. Run by hand when a month is published; it
prints the months that are new against the newest file of the same year. Rates of a month without
a file stay the Rückfrage `kurs_fehlt`, answered with the official rate typed in (exchange_rate.record).

    python3 scripts/bmf-kurse.py <file.csv | URL> [--source URL] [--abgerufen YYYY-MM-DD]

The rate of a month is published on the first working day of the following month; until then
the month has no rate (the previous month's rate only with the Finanzamt's permission). A URL of
bundesfinanzministerium.de needs a complete CA bundle (for example the Mozilla bundle of curl.se,
set with SSL_CERT_FILE).
"""

import datetime
import pathlib
import re
import sys
import urllib.request

MONATE = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"]


def lesen(text: str):
    """(jahr, {code: [rate of month 1, 2, ...]}, {month: fundstelle}) from the CSV text."""
    zeilen = [z.split(";") for z in text.splitlines()]
    m = re.search(r"Umrechnungskurse\s+(\d{4})", zeilen[0][0] if zeilen else "")
    if not m:
        raise SystemExit("not the BMF data set of the Umsatzsteuer-Umrechnungskurse: no year in the first line")
    jahr = int(m.group(1))
    kurse: dict[str, list[str]] = {}
    stellen = {}
    for z in zeilen:
        if len(z) > 2 and z[1].strip() == "1 Euro":
            for zelle in z[2:]:
                f = re.fullmatch(r"\s*(\d{1,3}(?:\.\d{3})*,\d+)\s+([A-Z]{3})\s*", zelle)
                if f:
                    kurse.setdefault(f.group(2), []).append(f.group(1).replace(".", "").replace(",", "."))
        f = re.match(r"\s*\[(\d{1,2})\]\s*entsprechend (BMF-Schreiben vom .+?) - (III [^()]+?)\s*\(", z[0])
        if f:
            stellen[int(f.group(1))] = f"{f.group(2)}, {f.group(3).strip()}"
    if not kurse:
        raise SystemExit("no rates found in the file")
    return jahr, kurse, stellen


def schreiben(jahr, kurse, stellen, quelle, abgerufen, ziel: pathlib.Path) -> pathlib.Path:
    n = max(len(v) for v in kurse.values())
    for code, v in kurse.items():
        if len(v) != n:
            raise SystemExit(f"{code}: {len(v)} months, the others {n}; the table was not read completely")
    for mo in range(1, n + 1):
        if mo not in stellen:
            raise SystemExit(f"the BMF-Schreiben of month {mo} is not in the footnotes")
    kennung = f"bmf_{jahr}_{n:02d}"
    zeilen = [
        f"# BMF monthly average exchange rates for the Umsatzsteuer (§ 16 Abs. 6 Satz 1 UStG), {jahr},",
        f"# January to {MONATE[n - 1]}: written by scripts/bmf-kurse.py from the BMF data portal (D-280,",
        "# kb umsatzsteuer/waehrungsumrechnung.md). Per entry: waehrung (ISO 4217), monat (YYYY-MM),",
        "# kurs (units per euro; euro = amount / kurs), fundstelle (the BMF-Schreiben of the month).",
        'art = "kurs"',
        f'kennung = "{kennung}"',
        f"gueltig_ab = {jahr}-01-01",
        "",
        "[quelle]",
        f'url = "{quelle}"',
        f"abgerufen_am = {abgerufen}",
        "",
        "[verifikation]",
        "quelle = true # read from the CSV of the BMF data portal by scripts/bmf-kurse.py",
        "zweite_ableitung = false",
        "golden_tests = true",
    ]
    for code in sorted(kurse):
        for mo, kurs in enumerate(kurse[code], start=1):
            zeilen += [
                "",
                "[[eintrag]]",
                f'schluessel = "{code}-{jahr}-{mo:02d}"',
                f'waehrung = "{code}"',
                f'monat = "{jahr}-{mo:02d}"',
                f'kurs = "{kurs}"',
                f'fundstelle = "{stellen[mo]}"',
            ]
    datei = ziel / f"kurs-{kennung}-{jahr}-01-01.toml"
    datei.write_text("\n".join(zeilen) + "\n", encoding="utf-8")
    return datei


def neue_monate(ziel: pathlib.Path, jahr: int, n: int) -> list[str]:
    alt = sorted(ziel.glob(f"kurs-bmf_{jahr}_*-{jahr}-01-01.toml"))
    bis = 0
    for d in alt:
        m = re.search(rf"bmf_{jahr}_(\d\d)", d.name)
        bis = max(bis, int(m.group(1)) if m else 0)
    return [f"{jahr}-{mo:02d}" for mo in range(bis + 1, n + 1)]


def main(argv):
    if not argv or argv[0].startswith("-"):
        raise SystemExit(__doc__)
    arg = argv[0]
    quelle = arg if arg.startswith("https://") else None
    abgerufen = datetime.date.today().isoformat()
    ziel = pathlib.Path(__file__).resolve().parent.parent / "regelwerk"
    i = 1
    while i < len(argv):
        if argv[i] == "--source":
            quelle, i = argv[i + 1], i + 2
        elif argv[i] == "--abgerufen":
            abgerufen, i = argv[i + 1], i + 2
        elif argv[i] == "--ziel":
            ziel, i = pathlib.Path(argv[i + 1]), i + 2
        else:
            raise SystemExit(f"unknown option {argv[i]}")
    if quelle is None:
        raise SystemExit("give --source <URL of the publication> for a local file")
    pfad = arg
    if arg.startswith("https://"):
        pfad, _ = urllib.request.urlretrieve(arg)
    jahr, kurse, stellen = lesen(pathlib.Path(pfad).read_bytes().decode("iso-8859-1"))
    n = max(len(v) for v in kurse.values())
    neu = neue_monate(ziel, jahr, n)
    datei = schreiben(jahr, kurse, stellen, quelle, abgerufen, ziel)
    print(f"written: {datei.name}: {len(kurse)} currencies, {jahr}-01 to {jahr}-{n:02d}")
    print("new months: " + (", ".join(neu) if neu else "none"))


if __name__ == "__main__":
    main(sys.argv[1:])
