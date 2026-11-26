#!/usr/bin/env python3
"""sepa-pruefen.py <file.xml> [...]: validate SEPA credit transfer files against the schema of the
Deutsche Kreditwirtschaft pain.001.001.09_GBIC_5.xsd (Anlage 3 of the DFÜ-Abkommen, version 26.11).
Prints `OK <file>` or `ABGELEHNT <file>: <reason>` per file. Exit 0: all accepted; 1: one rejected;
2: setup error.

The DK publishes the schema inside the ZIP "DK-TVS_SEPA_GBIC_5zzglISO_Originale" on its page
"Ergänzende Dokumente" behind a link that expires; the script reads the page for the current link,
downloads the ZIP once, takes the schema out of it into ${XDG_CACHE_HOME:-~/.cache}/decuma-orakel
and checks its pinned SHA-256 on every run (kb banking/sepa-ueberweisung-pain001.md). A schema
fetched by hand can be given in DECUMA_SEPA_SCHEMA (same checksum). Nothing of it enters the
repository. Needs the Python package `xmlschema` (in a virtual environment; the case suite runs the
interpreter in DECUMA_ORAKEL_PYTHON); run with `python -I`.
"""
import hashlib
import io
import os
import re
import sys
import urllib.request
import zipfile

SEITE = "https://www.ebics.de/de/datenformate/ergaenzende-dokumente"
ZIP = "DK-TVS_SEPA_GBIC_5zzglISO_Originale.zip"
NAME = "pain.001.001.09_GBIC_5.xsd"
SHA256 = "d64da6e1553cf8dd38f98818fe3234fb79daec792d0a69483a1ab8e90dec8b8c"


def laden(url):
    with urllib.request.urlopen(url, timeout=60) as r:
        return r.read()


def schema_pfad():
    p = os.environ.get("DECUMA_SEPA_SCHEMA")
    if not p:
        d = os.path.join(os.environ.get("XDG_CACHE_HOME", os.path.expanduser("~/.cache")), "decuma-orakel")
        os.makedirs(d, exist_ok=True)
        p = os.path.join(d, NAME)
        if not os.path.exists(p):
            seite = laden(SEITE).decode("utf-8", "replace")
            link = re.search(r'href="([^"]*/' + re.escape(ZIP) + ')"', seite)
            if not link:
                raise RuntimeError(f"no link to {ZIP} on {SEITE}")
            daten = laden(urllib.request.urljoin(SEITE, link.group(1)))
            with zipfile.ZipFile(io.BytesIO(daten)) as z, open(p, "wb") as f:
                f.write(z.read(NAME))
    with open(p, "rb") as f:
        if hashlib.sha256(f.read()).hexdigest() != SHA256:
            raise RuntimeError(f"checksum of {p} differs from the pinned one")
    return p


def main():
    try:
        import xmlschema
    except ImportError:
        print("setup: the Python package xmlschema is missing (pip install xmlschema)", file=sys.stderr)
        return 2
    try:
        schema = xmlschema.XMLSchema(schema_pfad())
    except Exception as e:  # download, archive or checksum
        print(f"setup: {e}", file=sys.stderr)
        return 2
    rc = 0
    for datei in sys.argv[1:]:
        fehler = list(schema.iter_errors(datei))
        if fehler:
            rc = 1
            print(f"ABGELEHNT {datei}: {fehler[0].reason}")
        else:
            print(f"OK {datei}")
    return rc


if __name__ == "__main__":
    sys.exit(main())
