#!/usr/bin/env python3
"""eric-protokoll-pruefen.py <file.xml> [...]: the protocol print of each data set by the official library
(ERIC_VALIDIERE + ERIC_DRUCKE, preview, no certificate, nothing sent, in an empty network namespace) does
not show our Hersteller-ID more often than the data set itself holds it (a PLZ or a group of the
Steuernummer may equal it). The same rule as the worker's guard (crates/decuma-eric-worker, id_count),
read independently here: every stream unpacked, literal strings with their escapes, hex as UTF-16 or bytes,
kerned TJ arrays joined. The placeholders NR and FA of a golden data set become the first official test
number and the test Finanzamt (as eric-testversand.py does). The ID is never printed.
Needs DECUMA_ERIC_HOME and DECUMA_ELSTER_HERSTELLER_ID (eric-pruefen.py). Exit 0: every print is clean;
1: one shows the ID or cannot be read; 2: setup missing. A Datenart the library does not print: skipped.
"""
import ctypes
import importlib.util
import os
import re
import sys
import tempfile
import zlib

_spec = importlib.util.spec_from_file_location("eric", os.path.join(os.path.dirname(os.path.abspath(__file__)), "eric-pruefen.py"))
P = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(P)

DRUCKE, FINANZAMT = 1 << 5, "9198"
CB = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_uint32, ctypes.c_void_p)


class Druck(ctypes.Structure):
    _fields_ = [("version", ctypes.c_uint32), ("vorschau", ctypes.c_uint32), ("duplex", ctypes.c_uint32),
                ("pdfName", ctypes.c_char_p), ("fussText", ctypes.c_char_p), ("cb", CB), ("data", ctypes.c_void_p)]


def strings(content):
    """The text of a content stream: each string on its own line, the parts of one TJ array joined."""
    out, i, n, depth = [], 0, len(content), 0
    cur = ""
    while i < n:
        c = content[i]
        if c == "[":
            depth += 1
        elif c == "]":
            depth -= 1
            out.append(cur)
            cur = ""
        elif c == "(":
            i, s = literal(content, i + 1)
            cur = cur + s if depth else s
            if not depth:
                out.append(cur)
                cur = ""
            continue
        elif c == "<" and content[i + 1 : i + 2] != "<":
            j = content.find(">", i)
            h = re.sub(r"\s", "", content[i + 1 : j])
            if re.fullmatch(r"[0-9A-Fa-f]*", h):
                b = bytes.fromhex(h + "0" * (len(h) % 2))
                s = b.decode("utf-16-be", "replace") if len(b) % 2 == 0 and b[::2] == b"\0" * (len(b) // 2) else b.decode("latin-1")
                cur = cur + s if depth else s
                if not depth:
                    out.append(cur)
                    cur = ""
            i = j + 1
            continue
        i += 1
    return "\n".join(out + [cur])


def literal(t, i):
    out, level = [], 1
    while i < len(t):
        c = t[i]
        if c == "\\" and i + 1 < len(t):
            m = re.match(r"[0-7]{1,3}", t[i + 1 :])
            if m:
                out.append(chr(int(m[0], 8)))
                i += 1 + len(m[0])
                continue
            out.append({"n": "\n", "r": "\r", "t": "\t", "b": "\b", "f": "\f"}.get(t[i + 1], t[i + 1]))
            i += 2
            continue
        if c == "(":
            level += 1
        elif c == ")":
            level -= 1
            if level == 0:
                return i + 1, "".join(out)
        out.append(c)
        i += 1
    return i, "".join(out)


def text(pdf):
    """None when a packed stream cannot be read (counted as showing the ID)."""
    parts = [pdf.decode("latin-1")]
    for body in re.findall(rb"(?<!end)stream\r?\n(.*?)\r?\nendstream", pdf, re.S):
        try:
            parts.append(zlib.decompress(body).decode("latin-1"))
        except zlib.error:
            return None
    return "\n".join(strings(p) for p in parts)


def alone(t, i):
    return len(re.findall(rf"(?<![0-9A-Za-z]){re.escape(i)}(?![0-9A-Za-z])", t))


def main(files):
    if not P.vorhanden():
        print("SETUP DECUMA_ERIC_HOME or DECUMA_ELSTER_HERSTELLER_ID missing")
        return 2
    P.ohne_netz()
    tmp = tempfile.mkdtemp(prefix="decuma-eric-")
    e = P.Eric(tmp)
    bad = 0
    try:
        for f in files:
            daten = P.lesen(f).replace(b"<Steuernummer>NR<", b"<Steuernummer>" + (FINANZAMT + "011310010").encode() + b"<").replace(b">FA</Empfaenger>", b">" + FINANZAMT.encode() + b"</Empfaenger>")
            version, _, art = P.datenartversion(daten)
            pdfs = []
            take = CB(lambda _n, data, size, _u: pdfs.append(ctypes.string_at(data, size)) or 0)
            d = Druck(4, 1, 0, None, None, take, None)
            rc, _ = e.puffer(lambda p: e.api.EricBearbeiteVorgang(e.mit_id(daten), version.encode(), P.VALIDIERE | DRUCKE, ctypes.byref(d), None, p, None))
            if rc or not pdfs:
                print(f"protocol preview {os.path.basename(f)} ({art}): skipped (no print, return code {rc})")
                continue
            allowed = daten.decode("utf-8", "replace").count(e.id)
            shown = [None if (t := text(p)) is None else alone(t, e.id) for p in pdfs]
            ok = all(s is not None and s <= allowed for s in shown)
            bad += not ok
            print(f"protocol preview {os.path.basename(f)} ({art}): {len(pdfs)} PDF, {'no Hersteller-ID' if ok else 'SHOWS THE HERSTELLER-ID or unreadable'} (print shows it {shown} times, the data set {allowed})")
    finally:
        e.ende()
    return 1 if bad else 0


if __name__ == "__main__":
    if len(sys.argv) < 2:
        print(__doc__)
        sys.exit(2)
    sys.exit(main(sys.argv[1:]))
