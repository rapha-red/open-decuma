#!/usr/bin/env python3
"""Independent reader of DATEV-Format files (EXTF Buchungsstapel) as oracle of the writer.

Usage: python3 -I scripts/orakel/datev-pruefen.py <file.csv> [...]
Loads the cross-check script of the case catalog (`testfaelle/datev-format/gegenrechnung.py` of the
knowledge-base checkout in $DECUMA_KATALOG_REPO; it is not part of this repository and shares no
code with it) and reads every file with its reader. Prints per file `OK <file> <bookings> <sum>`
or `ABGELEHNT <file>: <reason>`. Exit 0: all read; 1: one refused; 2: oracle not configured.
"""
import importlib.util, os, sys
from decimal import Decimal

repo = os.environ.get("DECUMA_KATALOG_REPO")
pfad = repo and os.path.join(repo, "testfaelle/datev-format/gegenrechnung.py")
if not pfad or not os.path.exists(pfad):
    print("oracle not configured: set DECUMA_KATALOG_REPO to the knowledge-base checkout", file=sys.stderr)
    sys.exit(2)
spec = importlib.util.spec_from_file_location("gegenrechnung", pfad)
g = importlib.util.module_from_spec(spec)
spec.loader.exec_module(g)
fehler = 0
for datei in sys.argv[1:]:
    try:
        _, buchungen, _ = g.read(open(datei, "rb").read())
        summe = sum(Decimal(b["betrag"]) for b in buchungen)
        print(f"OK {datei} {len(buchungen)} {summe:.2f}")
    except g.Refused as grund:
        fehler += 1
        print(f"ABGELEHNT {datei}: {grund}")
sys.exit(1 if fehler else 0)
