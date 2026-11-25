#!/usr/bin/env python3
"""sepa-pruefen.py <file.xml> [...]: validate SEPA credit transfer files against the official
ISO 20022 schema pain.001.001.09 (iso20022.org, message definition of 2019). Prints `OK <file>` or
`ABGELEHNT <file>: <reason>` per file. Exit 0: all accepted; 1: one rejected; 2: setup error.

The schema is downloaded once into ${XDG_CACHE_HOME:-~/.cache}/decuma-orakel and its pinned SHA-256
is checked on every run; nothing of it enters the repository. Needs the Python package `xmlschema`
(pip install xmlschema, in a virtual environment); run with `python3 -I`.
"""
import hashlib
import os
import sys
import urllib.request

URL = "https://www.iso20022.org/sites/default/files/documents/messages/pain/schemas/pain.001.001.09.xsd"
SHA256 = "de038b373e47b0077b1832ddd81f4b2f1eb25d35721f62da1e38b7f5a09fda24"


def schema_pfad():
    d = os.path.join(os.environ.get("XDG_CACHE_HOME", os.path.expanduser("~/.cache")), "decuma-orakel")
    os.makedirs(d, exist_ok=True)
    p = os.path.join(d, "pain.001.001.09.xsd")
    if not os.path.exists(p):
        urllib.request.urlretrieve(URL, p)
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
    except Exception as e:  # download or checksum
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
