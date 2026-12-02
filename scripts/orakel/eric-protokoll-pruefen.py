#!/usr/bin/env python3
"""eric-protokoll-pruefen.py <file.xml> [...]: the protocol print of each data set by the official library
(ERIC_VALIDIERE + ERIC_DRUCKE, preview, no certificate, nothing sent, in an empty network namespace) does
not show our Hersteller-ID more often than the data set itself holds it (a PLZ or a group of the
Steuernummer may equal it). The same rule as the worker's guard (crates/decuma-eric-worker, id_count),
read independently here: the digits of every text-showing operator of a stream, in order, searched also
across operators; a filter other than FlateDecode, or one that does not unpack, fails. The placeholders NR and FA of a golden data set become the first official test
number and the test Finanzamt (as eric-testversand.py does). The ID is never printed.
Needs DECUMA_ERIC_HOME and DECUMA_ELSTER_HERSTELLER_ID (eric-pruefen.py). Exit 0: every print is clean;
1: one shows the ID or cannot be read; 2: setup missing; 3: a data set was not printed (SKIPPED, never green).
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


REGULAR = re.compile(rb"[^\s()<>\[\]{}/%]+")


def shown_digits(content):
    """The digits of what a content stream shows: the strings of each text-showing operator (Tj, TJ, ', ")
    in order, joined; operands of other operators (positions, sizes) are not text."""
    out, pending, i, n = [], [], 0, len(content)
    while i < n:
        c = content[i : i + 1]
        if c.isspace():
            i += 1
        elif c == b"%":
            j = content.find(b"\n", i)
            i = n if j < 0 else j
        elif c == b"(":
            i, s = literal(content, i + 1)
            pending.append(s)
        elif content[i : i + 2] in (b"<<", b">>"):
            i += 2
        elif c == b"<":
            j = content.find(b">", i)
            j = n if j < 0 else j
            h = re.sub(rb"\s", b"", content[i + 1 : j])
            pending.append(bytes.fromhex((h + b"0" * (len(h) % 2)).decode()) if re.fullmatch(rb"[0-9A-Fa-f]*", h) else b"")
            i = j + 1
        elif c in (b"[", b"]", b"{", b"}", b">"):
            i += 1
        elif c == b"/":
            m = REGULAR.match(content, i + 1)
            i = m.end() if m else i + 1
        else:
            m = REGULAR.match(content, i)
            if not m:
                i += 1
                continue
            tok = m.group()
            i = m.end()
            if re.fullmatch(rb"[-+.0-9]+", tok):
                continue
            if tok in (b"Tj", b"TJ", b"'", b'"'):
                out.extend(pending)
            pending = []
    return re.sub(rb"[^0-9]", b"", b"".join(out)).decode()


def literal(t, i):
    out, level = bytearray(), 1
    while i < len(t):
        c = t[i]
        if c == 0x5C and i + 1 < len(t):
            m = re.match(rb"[0-7]{1,3}", t[i + 1 : i + 4])
            if m:
                out.append(int(m.group(), 8) & 0xFF)
                i += 1 + len(m.group())
                continue
            out.append(t[i + 1])
            i += 2
            continue
        if c == 0x28:
            level += 1
        elif c == 0x29:
            level -= 1
            if level == 0:
                return i + 1, bytes(out)
        out.append(c)
        i += 1
    return i, bytes(out)


def streams(pdf):
    """The content of every stream, unpacked; None when a filter is not FlateDecode alone or does not unpack."""
    out = []
    for m in re.finditer(rb"(?<!end)stream\r?\n", pdf):
        end = pdf.find(b"endstream", m.end())
        if end < 0:
            return None
        body = pdf[m.end() : end]
        head = pdf[pdf.rfind(b"obj", 0, m.start()) : m.start()]
        f = re.search(rb"/Filter\s*(\[[^\]]*\]|/\w+)", head)
        names = re.findall(rb"/(\w+)", f.group(1)) if f else []
        if names and names != [b"FlateDecode"]:
            return None
        if not names:
            out.append(body)
            continue
        z = zlib.decompressobj()
        try:
            data = z.decompress(body)
        except zlib.error:
            return None
        if not z.eof:
            return None
        out.append(data)
    return out


def id_count(pdf, i):
    parts = streams(pdf)
    if parts is None:
        return None
    return sum(overlapping(shown_digits(p), i) for p in parts)


def overlapping(digits, i):
    return sum(1 for k in range(len(digits) - len(i) + 1) if digits.startswith(i, k))


def allowed(daten, i):
    """How often the data set's values hold the number, on the same basis: digits of the text, tags left out."""
    return overlapping(re.sub(r"[^0-9]", "", re.sub(r"<[^>]*>", "", daten)), i)


def main(files):
    if not P.vorhanden():
        print("SETUP DECUMA_ERIC_HOME or DECUMA_ELSTER_HERSTELLER_ID missing")
        return 2
    P.ohne_netz()
    tmp = tempfile.mkdtemp(prefix="decuma-eric-")
    e = P.Eric(tmp)
    bad = skipped = 0
    try:
        for f in files:
            daten = fuellen(P.lesen(f))
            version, _, art = P.datenartversion(daten)
            pdfs = []
            take = CB(lambda _n, data, size, _u: pdfs.append(ctypes.string_at(data, size)) or 0)
            d = Druck(4, 1, 0, None, None, take, None)
            rc, _ = e.puffer(lambda p: e.api.EricBearbeiteVorgang(e.mit_id(daten), version.encode(), P.VALIDIERE | DRUCKE, ctypes.byref(d), None, p, None))
            if rc or not pdfs:
                skipped += 1
                print(f"SKIPPED protocol preview {os.path.basename(f)} ({art}): no print (return code {rc}); its protocol is not checked")
                continue
            ok_count = allowed(daten.decode("utf-8", "replace"), e.id)
            shown = [id_count(p, e.id) for p in pdfs]
            ok = all(s is not None and s <= ok_count for s in shown)
            bad += not ok
            print(f"protocol preview {os.path.basename(f)} ({art}): {len(pdfs)} PDF, {'no Hersteller-ID' if ok else 'SHOWS THE HERSTELLER-ID or unreadable'} (print shows it {shown} times, the data set {ok_count})")
    finally:
        e.ende()
    return 1 if bad else 3 if skipped else 0


def fuellen(daten):
    """The placeholders of a golden data set: the first official test number and the test Finanzamt; for the
    Zusammenfassende Meldung synthetic USt-IdNrn. of a format the library accepts."""
    for alt, neu in ((b"<Steuernummer>NR<", f"<Steuernummer>{FINANZAMT}011310010<"), (b">FA</Empfaenger>", f">{FINANZAMT}</Empfaenger>"),
                     (b"DEID", "DE" + "123456788"), (b"FRID", "FR" + "12345" + "678901")):
        daten = daten.replace(alt, neu.encode())
    return daten


if __name__ == "__main__":
    if len(sys.argv) < 2:
        print(__doc__)
        sys.exit(2)
    sys.exit(main(sys.argv[1:]))
