#!/usr/bin/env python3
"""eric-testversand.py: one test transmission with ERiC (item 3 of the level-3 gate, docs/verification.md),
started by hand by the publisher only. Nothing calls it: no test, no gate, no product code.

Usage (python -I): eric-testversand.py [--send] <file.xml>
  Without --send a DRY RUN: every check below and the plausibility check, in a process without network; the
  certificate and the PIN are not opened.
Checks, each a refusal before the library is loaded:
  1. exactly one Testmerker, 700000004 (deleted on arrival at the ELSTER Annahmeserver, no processing);
  2. Vorgang send-Auth, every Empfaenger the test Finanzamt 9198, every Steuernummer one of the official
     test numbers (ERiC-Entwicklerhandbuch 44.3.6.0, Tabelle 6-5);
  3. the certificate file is byte for byte one of the official ELSTER test certificates (SHA-256 below); any
     other file, a real certificate above all, is refused unread by the library.
Needs DECUMA_ERIC_HOME and DECUMA_ELSTER_HERSTELLER_ID (eric-pruefen.py), and
  DECUMA_ELSTER_TESTZERTIFIKAT       path of the official test certificate (.pfx), outside every repository
  DECUMA_ELSTER_TESTZERTIFIKAT_PIN   path of a file with its PIN (never printed)
Contacts datenannahme.elster.de:443 (and, for the product, nothing else) only with --send.
Exit 0: dry run passed / accepted by the server; 1: refused or rejected; 2: setup missing.
"""
import ctypes
import hashlib
import importlib.util
import os
import re
import shutil
import sys
import tempfile
import xml.etree.ElementTree as ET

_spec = importlib.util.spec_from_file_location("eric", os.path.join(os.path.dirname(os.path.abspath(__file__)), "eric-pruefen.py"))
P = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(P)

TESTMERKER, FINANZAMT, SENDE = "700000004", "9198", 1 << 2
# 198/113/... of Tabelle 6-5, in the ELSTER format.
NUMMERN = "10010 10029 10037 10045 10053 10061 10088 10096 10118 10126 10193 10207 10215 10223 10231 10290 10339 10347 10355 10363 10371 10398 10401"
STEUERNUMMERN = {f"{FINANZAMT}0113{n}" for n in NUMMERN.split()}
# Test_Zertifikate.zip and Test_Zertifikate_3072_Bit.zip of download.elster.de: organisation certificates.
ZERTIFIKATE = {
    "01e8463db831433ce5d7c9d678bcbc63900c90ca33b102dd262ce6ef96b1158e": "test-softorg-pse_3072.pfx",
    "bd0ef926b198fe75437246bce43788ee6edb15079c564c656d8530586ee12ff3": "test-softorg-pse.pfx",
}


def einwaende(daten):
    """Why this data set must not be sent; empty: none."""
    try:
        doc = ET.fromstring(daten)
    except ET.ParseError as e:
        return [f"not well-formed: {e}"]
    texte = lambda n: [(e.text or "").strip() for e in doc.iter() if e.tag.rsplit("}", 1)[-1] == n]
    v = []
    if texte("Testmerker") != [TESTMERKER] or doc.findtext(f"{P.E}TransferHeader/{P.E}Testmerker") != TESTMERKER:
        v.append(f"Testmerker {texte('Testmerker')}, only {TESTMERKER} is sent")
    if texte("Vorgang") != ["send-Auth"]:
        v.append("Vorgang is not send-Auth")
    if not texte("Empfaenger") or any(x != FINANZAMT for x in texte("Empfaenger")):
        v.append(f"Empfaenger {texte('Empfaenger')}, only the test Finanzamt {FINANZAMT}")
    # Every 13-digit number of the data set, whatever the field is called.
    if fremd := {x for x in re.findall(rb"(?<!\d)\d{13}(?!\d)", daten) if x.decode() not in STEUERNUMMERN}:
        v.append(f"{len(fremd)} number(s) of 13 digits that are no official test Steuernummer")
    return v


def zertifikat():
    """(path, PIN path, name) of the official test certificate, else RuntimeError."""
    pfx, pin = (os.environ.get(k, "") for k in ("DECUMA_ELSTER_TESTZERTIFIKAT", "DECUMA_ELSTER_TESTZERTIFIKAT_PIN"))
    if not os.path.isfile(pfx) or not os.path.isfile(pin):
        raise RuntimeError("DECUMA_ELSTER_TESTZERTIFIKAT or DECUMA_ELSTER_TESTZERTIFIKAT_PIN names no file")
    name = ZERTIFIKATE.get(hashlib.sha256(P.lesen(pfx)).hexdigest())
    if not name:
        raise RuntimeError("the certificate is not an official ELSTER test certificate")
    return pfx, pin, name


class Krypto(ctypes.Structure):
    _fields_ = [("version", ctypes.c_uint32), ("zertifikatHandle", ctypes.c_uint32), ("pin", ctypes.c_char_p)]


def senden(e, daten, pfx, pin):
    """ERIC_VALIDIERE + ERIC_SENDE (EBV-5) with the test certificate: (return code, server answer)."""
    handle, info = ctypes.c_uint32(), ctypes.c_uint32()
    rc = e.api.EricGetHandleToCertificate(ctypes.byref(handle), ctypes.byref(info), pfx.encode())
    if rc:
        return rc, ""
    try:
        with open(pin, "rb") as f:
            k = Krypto(3, handle.value, f.read().strip())
        version = P.datenartversion(daten)[0].encode()
        antwort = e.api.EricRueckgabepufferErzeugen()
        try:
            rc, _ = e.puffer(
                lambda p: e.api.EricBearbeiteVorgang(e.mit_id(daten), version, P.VALIDIERE | SENDE, None, ctypes.byref(k), p, antwort)
            )
            return rc, (e.api.EricRueckgabepufferInhalt(antwort) or b"").decode("utf-8", "replace")
        finally:
            e.api.EricRueckgabepufferFreigeben(antwort)
    finally:
        e.api.EricCloseHandleToCertificate(handle)


def main(argv):
    wirklich = argv[:1] == ["--send"]
    argv = argv[1:] if wirklich else argv
    if len(argv) != 1 or argv[0].startswith("-"):
        print(__doc__)
        return 2
    daten = P.lesen(argv[0])
    v = einwaende(daten)
    if v:
        print("REFUSED: " + "; ".join(v))
        return 1
    if not P.vorhanden():
        print("SETUP DECUMA_ERIC_HOME or DECUMA_ELSTER_HERSTELLER_ID missing")
        return 2
    tmp = tempfile.mkdtemp(prefix="decuma-eric-")
    try:
        try:
            pfx, pin, name = zertifikat()
        except RuntimeError as x:
            print(f"REFUSED: {x}")
            return 1
        if not wirklich:
            P.ohne_netz()
        e = P.Eric(tmp)
        try:
            u = e.urteil(daten)
            if u["art"] != "ok":
                print(f"REFUSED: plausibility {u['art']}: {', '.join(u['fehler'])}")
                return 1
            if not wirklich:
                print(f"DRY RUN {argv[0]}: {u['datenart']}, Testmerker {TESTMERKER}, {name}, ERiC {e.release()}: ready; nothing sent, no network")
                return 0
            rc, antwort = senden(e, daten, pfx, pin)
            feld = lambda n: ", ".join(re.findall(rf"<(?:\w+:)?{n}>([^<]*)<", antwort)) or "-"
            print(f"SENT {argv[0]}: ERiC return code {rc}, TransferTicket {feld('TransferTicket')}, server code {feld('Code')}, {feld('Text')}")
            return 1 if rc else 0
        finally:
            e.ende()
    except (OSError, RuntimeError) as x:
        print(f"SETUP {x}")
        return 2
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
