#!/usr/bin/env python3
"""Writes the rule data of the BMF monthly exchange rates (owner decision D-280, Books 4).

Reads the BMF publication "Monatlich fortgeschriebene Übersicht <Jahr> Umsatzsteuer-
Umrechnungskurse" (the PDF, a path or its URL) and writes regelwerk/kurs-bmf_<jahr>_<mm>-<jahr>-01-01.toml
with every listed currency and month, the BMF-Schreiben of each month (the footnotes of the
overview), the source URL and the retrieval date. Run by hand when a month is published; it
prints the months that are new against the newest file of the same year. Rates of a month without
a file stay the Rückfrage `kurs_fehlt`, answered with the official rate typed in (kurs.erfassen).

    python3 scripts/bmf-kurse.py <file.pdf | URL> [--quelle URL] [--abgerufen YYYY-MM-DD]

Needs the package pypdf. A URL of bundesfinanzministerium.de needs a complete CA bundle
(for example the Mozilla bundle of curl.se, set with SSL_CERT_FILE).
"""

import datetime
import pathlib
import re
import sys
import urllib.request

MONATE = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"]


def text_der_datei(pfad: str) -> str:
    import pypdf

    return "\n".join(seite.extract_text() for seite in pypdf.PdfReader(pfad).pages)


def lesen(text: str):
    """(jahr, {code: [rate of month 1, 2, ...]}, {month: fundstelle})."""
    m = re.search(r"Übersicht\s+(\d{4})", text)
    if not m:
        raise SystemExit("not the BMF overview of the Umsatzsteuer-Umrechnungskurse: no year found")
    jahr = int(m.group(1))
    tabelle, _, fuss = text.partition("Abruf als Datensatz")
    kurse: dict[str, list[str]] = {}
    toks = tabelle.split()
    for i, t in enumerate(toks[:-1]):
        # German number format: thousands with ".", decimals with "," (IDR 19.757,02).
        if re.fullmatch(r"\d{1,3}(\.\d{3})*,\d+", t) and re.fullmatch(r"[A-Z]{3}", toks[i + 1]):
            kurse.setdefault(toks[i + 1], []).append(t.replace(".", "").replace(",", "."))
    stellen = {}
    for z in fuss.splitlines():
        f = re.match(r"\s*(\d{1,2})\s+entsprechend (BMF-Schreiben vom .+?) - (III [^()]+?)\s*\(", z)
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
        f"# January to {MONATE[n - 1]}: written by scripts/bmf-kurse.py from the BMF overview (D-280,",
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
        "quelle = true # read from the BMF overview by scripts/bmf-kurse.py",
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
        if argv[i] == "--quelle":
            quelle, i = argv[i + 1], i + 2
        elif argv[i] == "--abgerufen":
            abgerufen, i = argv[i + 1], i + 2
        elif argv[i] == "--ziel":
            ziel, i = pathlib.Path(argv[i + 1]), i + 2
        else:
            raise SystemExit(f"unknown option {argv[i]}")
    if quelle is None:
        raise SystemExit("give --quelle <URL of the publication> for a local file")
    pfad = arg
    if arg.startswith("https://"):
        pfad, _ = urllib.request.urlretrieve(arg)
    jahr, kurse, stellen = lesen(text_der_datei(pfad))
    n = max(len(v) for v in kurse.values())
    neu = neue_monate(ziel, jahr, n)
    datei = schreiben(jahr, kurse, stellen, quelle, abgerufen, ziel)
    print(f"written: {datei.name}: {len(kurse)} currencies, {jahr}-01 to {jahr}-{n:02d}")
    print("new months: " + (", ".join(neu) if neu else "none"))


if __name__ == "__main__":
    main(sys.argv[1:])
