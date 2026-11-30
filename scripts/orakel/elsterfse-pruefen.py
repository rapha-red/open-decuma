#!/usr/bin/env python3
"""elsterfse-pruefen.py: checks ElsterFSE data sets (Fragebogen zur steuerlichen Erfassung) of the
Datenarten KapG and EUn, version 202401, in two stages (kb verwaltung/fragebogen-datensatz-elsterfse.md,
"Was welche Prüfung abdeckt"):

  1. Schema: the official XSD `elster11_FsE_<Datenart>_202401_extern.xsd` (envelope and Nutzdaten) with
     lxml, else xmllint. Every Nutzdaten element is optional there, so a data set without its mandatory
     fields passes this stage.
  2. Rules: the sheet "<Datenart> - Regeln" of the official Jahresdokumentation, read at run time and
     interpreted here: every current rule (not deleted, not "(alt)") is evaluated on every instance of
     its Kontext, an absent Kontext as one empty instance, and reports its official error code.
     Fehler reject the file, Hinweise are printed only.
  3. ERiC plausibility without sending (eric-pruefen.py, plugin checkElsterFSE), with the library
     (DECUMA_ERIC_HOME) and our own Hersteller-ID; without them the last line says
     `stage 3 ... skipped (needs Hersteller-ID)`. A file is accepted when every stage that ran accepts it;
     a difference between stage 2 and 3 is a line `stage 2/3 differ <file>: ...`.

Usage (run with `python -I`, the interpreter of DECUMA_ORAKEL_PYTHON; scripts/orakel/elsterfse-pruefen.sh):
  elsterfse-pruefen.py --setup [<ERiC-44.3.6.0-Dokumentation.zip>]   fetch (or take) the archive, check its
        pinned SHA-256, extract the ElsterFSE files into ${XDG_CACHE_HOME:-~/.cache}/decuma-orakel, drop the archive
  elsterfse-pruefen.py <file.xml> [...]       one line per file: `OK <file>` or `ABGELEHNT <file>: <codes>`
        (`schema` for stage 1, with the reason on the next line); `HINWEIS <file>: <codes>`
  elsterfse-pruefen.py --fixtures <fixtures.toml>   the official samples and their mutations: one line per
        fixture `PASS <id> <expect>` or `FAIL <id> ...`, then a summary line
Exit 0: all accepted (or all fixtures pass); 1: a file rejected (a fixture failed); 2: setup missing.
The date the rules compare with (`Heute`) is DECUMA_HEUTE (YYYY-MM-DD), else today.
Nothing of the archive enters the repository or an image (ERiC licence).
"""
import datetime
import functools
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
import xml.etree.ElementTree as ET
import zipfile
from decimal import Decimal, InvalidOperation

ARCHIV_URL = "https://download.elster.de/download/eric/eric_44/ERiC-44.3.6.0-Dokumentation.zip"
ARCHIV_SHA256 = "bad21c27ecce56d04fc04bccfd2dfa17b9ff2455aa878758100fc73a28492ad5"
VERSION = "202401"
DATENARTEN = ("KapG", "EUn")
# SHA-256 over the extracted files (sorted "path sha256" lines), checked on every run.
BAUM_SHA256 = "3ba9c071c14887875bb26329cc143dbe7bf1bcb09e3b2762b1640fe18dc766c8"
PREFIX = "ERiC-44.3.6.0/Dokumentation/"
CACHE = os.path.join(
    os.environ.get("XDG_CACHE_HOME", os.path.expanduser("~/.cache")), "decuma-orakel", "elsterfse-44.3.6.0"
)
ELSTER_NS = "http://www.elster.de/elsterxml/schema/v11"


def _gebraucht(name):
    if name.endswith("/"):
        return False
    if name.startswith(PREFIX + "ElsterBasisSchema/Schema/"):
        return True
    return any(name.startswith(f"{PREFIX}Datenarten/ElsterFSE/{d}/") and VERSION in name for d in DATENARTEN)


def baum_hash():
    zeilen = []
    for wurzel, _, dateien in os.walk(CACHE):
        for d in dateien:
            p = os.path.join(wurzel, d)
            with open(p, "rb") as f:
                zeilen.append(f"{os.path.relpath(p, CACHE)} {hashlib.sha256(f.read()).hexdigest()}")
    return hashlib.sha256("\n".join(sorted(zeilen)).encode()).hexdigest()


def setup(archiv=None):
    if archiv:
        with open(archiv, "rb") as f:
            daten = f.read()
    else:
        with urllib.request.urlopen(ARCHIV_URL, timeout=600) as r:
            daten = r.read()
    if hashlib.sha256(daten).hexdigest() != ARCHIV_SHA256:
        raise RuntimeError("checksum of the archive differs from the pinned one")
    shutil.rmtree(CACHE, ignore_errors=True)
    with zipfile.ZipFile(io.BytesIO(daten)) as z:
        for n in filter(_gebraucht, z.namelist()):
            ziel = os.path.join(CACHE, n[len(PREFIX):])
            os.makedirs(os.path.dirname(ziel), exist_ok=True)
            with open(ziel, "wb") as f:
                f.write(z.read(n))
    h = baum_hash()
    if h != BAUM_SHA256:
        raise RuntimeError(f"extracted files hash {h}, pinned {BAUM_SHA256}")


def pfad(datenart, art):
    d = os.path.join(CACHE, "Datenarten", "ElsterFSE", datenart)
    return {
        "xsd": os.path.join(d, "Schema", VERSION, f"elster11_FsE_{datenart}_{VERSION}_extern.xsd"),
        "ods": os.path.join(d, "Jahresdokumentation", f"Jahresdokumentation_FsE_{datenart}_{VERSION}.ods"),
        "beispiel": os.path.join(d, "Beispiele", f"FsE_{datenart}_{VERSION}.xml"),
    }[art]


# ---------------------------------------------------------------- stage 1: schema


class Schema:
    def __init__(self):
        try:
            from lxml import etree

            self.etree = etree
            self.schemata = {d: etree.XMLSchema(etree.parse(pfad(d, "xsd"))) for d in DATENARTEN}
        except ImportError:
            self.etree = None
            if not shutil.which("xmllint"):
                raise RuntimeError("neither the Python package lxml nor xmllint is installed")

    def fehler(self, datenart, xml_bytes):
        """None when valid, else the first reason."""
        if self.etree:
            s = self.schemata[datenart]
            try:
                doc = self.etree.fromstring(xml_bytes)
            except self.etree.XMLSyntaxError as e:
                return str(e)
            return None if s.validate(doc) else str(s.error_log[0].message)
        r = subprocess.run(
            ["xmllint", "--noout", "--schema", pfad(datenart, "xsd"), "-"], input=xml_bytes, capture_output=True
        )
        return None if r.returncode == 0 else r.stderr.decode(errors="replace").strip().splitlines()[0]


# ---------------------------------------------------------------- stage 2: rules of the Jahresdokumentation

ODS_NS = {
    "table": "urn:oasis:names:tc:opendocument:xmlns:table:1.0",
    "text": "urn:oasis:names:tc:opendocument:xmlns:text:1.0",
}


def _zelltext(c):
    def text(e):
        s = e.text or ""
        for k in e:
            tag = k.tag.split("}")[1]
            if tag == "s":
                s += " " * int(k.get(f"{{{ODS_NS['text']}}}c", "1"))
            elif tag in ("line-break", "tab"):
                s += " "
            else:
                s += text(k)
            s += k.tail or ""
        return s

    return " ".join(text(p) for p in c.findall("text:p", ODS_NS))


@functools.lru_cache
def _ods(datei):
    with zipfile.ZipFile(datei) as z:
        return ET.fromstring(z.read("content.xml"))


def ods_blatt(datei, blatt):
    """Rows of one sheet as lists of cell texts."""
    root = _ods(datei)
    t = next(
        x for x in root.iter(f"{{{ODS_NS['table']}}}table") if x.get(f"{{{ODS_NS['table']}}}name") == blatt
    )
    zeilen = []
    for r in t.iter(f"{{{ODS_NS['table']}}}table-row"):
        z = []
        for c in r:
            n = int(c.get(f"{{{ODS_NS['table']}}}number-columns-repeated", "1"))
            z.extend([_zelltext(c)] * min(n, 50))
        zeilen.append(z)
    return zeilen


def regeln(ods, blatt):
    """The current rules of a sheet "<blatt> - Regeln": (kontext, code, art, bedingung, text)."""
    kopf, *zeilen = ods_blatt(ods, f"{blatt} - Regeln")
    i = {k: kopf.index(k) for k in ("Kontext", "Fehlercode", "Prüfbedingung", "Fehler- /Hinweistext", "Regelart", "Änderungsinformation")}
    aus = []
    for z in zeilen:
        z = z + [""] * (len(kopf) - len(z))
        if not z[i["Fehlercode"]].strip() or z[i["Änderungsinformation"]] in ("GELOESCHT", "GEAENDERT_ALTE_VERSION"):
            continue
        aus.append(
            (z[i["Kontext"]].strip(), z[i["Fehlercode"]].strip(), z[i["Regelart"]].strip(), z[i["Prüfbedingung"]], z[i["Fehler- /Hinweistext"]])
        )
    return aus


def bekannte_pfade(ods, datenart):
    """Every current Kontext and field as a path below the Datenart element (sheets "<datenart> - ...")."""
    aus = set()
    for blatt, felder in (("Kontexte", False), ("Felder", True)):
        kopf, *zeilen = ods_blatt(ods, f"{datenart} - {blatt}")
        k, n, d = kopf.index("Kontext"), kopf.index("Name") if felder else None, kopf.index("Änderungsinformation")
        for z in zeilen:
            z = z + [""] * (len(kopf) - len(z))
            if z[d] in ("GELOESCHT", "GEAENDERT_ALTE_VERSION") or "(alt)" in " ".join(z[:2]):
                continue
            p = z[k].strip().removeprefix(f"/{datenart}").strip("/")
            if felder:
                p = f"{p}/{z[n].strip()}".strip("/")
            if p:
                aus.add(p)
    return aus


def aufloesen(baum, kontext, pfade, datenart):
    """A reference names a field or Kontext of the rule's Kontext or, by its unique name, one below it
    (rule 180000545 in Umsatzsteuer names KleinunternehmerRegelung/KleinUnternUSt as KleinUnternUSt),
    else the one of that name in the whole data set (EUn rule 180000360 in Inhaber/NatPers names
    OrdNrArt of Ordnungskriterium): rewrite it to the path from the rule's Kontext, or an absolute one."""

    def pfad_von(p, k):
        if p.startswith("/") or ".." in p or p == "RegelKontext":
            return p
        roh = p.replace("*", "").strip()
        voll = f"{k}/{roh}".strip("/")
        if voll in pfade:
            return p
        treffer = [x for x in pfade if x.startswith(f"{k}/" if k else "") and x.endswith("/" + roh)]
        if len(treffer) == 1:
            return treffer[0][len(k) + 1 if k else 0:]
        ueberall = [x for x in pfade if x == roh or x.endswith("/" + roh)]
        return f"/{datenart}/{ueberall[0]}" if not treffer and len(ueberall) == 1 else p

    def geh(e, k):
        if not isinstance(e, tuple):
            return e
        if e[0] == "wert":
            return ("wert", pfad_von(e[1], k))
        if e[0] == "pfad":
            p = pfad_von(e[1], k)
            mit = geh(e[2], f"{k}/{p.replace('*', '').rsplit('/', 1)[0]}".strip("/") if "/" in p else k) if e[2] else None
            return ("pfad", p, mit, e[3])
        return tuple(geh(x, k) if isinstance(x, tuple) else [geh(y, k) for y in x] if isinstance(x, list) else x for x in e)

    return geh(baum, kontext)


TOKEN = re.compile(
    r'\s*(?:(?P<str>"[^"]*")|(?P<num>-?\d+(?:\.\d+)?(?![\w/]))|(?P<op>==|!=|<=|>=|<|>)|(?P<ar>[*+-](?=\s))|(?P<feld>\[[^\]]+\])|(?P<sym>[(),{}])|(?P<name>[\w./*:]+))',
    re.UNICODE,
)


def tokens(s):
    pos, aus = 0, []
    s = s.strip()
    while pos < len(s):
        m = TOKEN.match(s, pos)
        if not m or m.end() == pos:
            raise SyntaxError(f"cannot read {s[pos:pos + 20]!r}")
        pos = m.end()
        art = m.lastgroup
        aus.append((art, m.group(art)))
    return aus


class Parser:
    """expr := und ('oder' und)*; und := vgl ('und' vgl)*; vgl := summe (op summe)?;
    summe := atom (('*' | '+' | '-') atom)*, evaluated left to right (the rules bracket with {})"""

    def __init__(self, s):
        self.t, self.i = tokens(s), 0

    def sieh(self, wert=None):
        if self.i >= len(self.t):
            return None
        a, w = self.t[self.i]
        return (a, w) if wert is None or w.lower() == wert else None

    def nimm(self, wert=None):
        x = self.sieh(wert)
        if x is None:
            raise SyntaxError(f"expected {wert} at {self.t[self.i:self.i + 3]}")
        self.i += 1
        return x

    def ganz(self):
        e = self.expr()
        if self.i != len(self.t):
            raise SyntaxError(f"trailing {self.t[self.i:]}")
        return e

    def expr(self):
        e = self.und()
        while self.sieh("oder"):
            self.i += 1
            e = ("oder", e, self.und())
        return e

    def und(self):
        e = self.vgl()
        while self.sieh("und"):
            self.i += 1
            e = ("und", e, self.vgl())
        return e

    def vgl(self):
        e = self.summe()
        if self.sieh() and self.sieh()[0] == "op":
            op = self.nimm()[1]
            e = ("vgl", op, e, self.summe())
        return e

    def summe(self):
        e = self.atom()
        while self.sieh() and self.sieh()[0] == "ar":
            e = ("ar", self.nimm()[1], e, self.atom())
        return e

    def atom(self):
        a, w = self.nimm()
        if w in ("(", "{"):
            e = self.expr()
            self.nimm({"(": ")", "{": "}"}[w])
            return e
        if a == "str":
            return ("lit", w[1:-1])
        if a == "num":
            return ("lit", Decimal(w))
        if a == "feld":
            return ("wert", w[1:-1].strip())
        if a == "name" and w in ("Wahr", "Falsch"):
            return ("lit", w == "Wahr")
        if a == "name" and w == "Heute":
            return ("heute",)
        if a == "name" and w == "Referenzjahr":
            return ("referenzjahr",)
        if a == "name" and self.sieh("("):
            if w not in FUNKTIONEN:
                raise SyntaxError(f"unknown function {w}")
            self.nimm("(")
            args = [self.arg()]
            while self.sieh(","):
                self.i += 1
                args.append(self.arg())
            self.nimm(")")
            return ("f", w, args)
        raise SyntaxError(f"unexpected {w}")

    def arg(self):
        a, w = self.t[self.i]
        if a in ("str", "num"):
            return self.atom()
        self.nimm()
        if self.sieh("mit"):
            self.i += 1
            return ("pfad", w, self.vgl(), None)
        if self.sieh("in"):
            self.i += 1
            werte = [self.nimm()[1].strip('"')]
            while self.sieh(",") and self.t[self.i + 1][0] == "str":
                self.i += 1
                werte.append(self.nimm()[1].strip('"'))
            return ("pfad", w, None, werte)
        return ("pfad", w, None, None)


class Leer:
    """A Kontext instance that is not in the data set (evaluated as one empty instance)."""

    def __init__(self, eltern):
        self.eltern = eltern


def lokal(e):
    return e.tag.rsplit("}", 1)[-1]


def kinder(knoten, name):
    if isinstance(knoten, Leer):
        return []
    return [k for k in knoten if lokal(k) == name]


def angegeben(e):
    return not isinstance(e, Leer) and (bool((e.text or "").strip()) or len(e) > 0)


def wert(e):
    return (e.text or "").strip()


class Auswertung:
    def __init__(self, wurzel, heute, referenzjahr=None):
        self.wurzel, self.heute, self.referenzjahr = wurzel, heute, referenzjahr
        self.eltern = {k: p for p in wurzel.iter() for k in p}

    def hoch(self, k):
        return k.eltern if isinstance(k, Leer) else self.eltern.get(k)

    def gehe(self, ctx, p):
        """Elements a path names from an instance; absolute paths start at the Datenart element."""
        if p == "RegelKontext":
            return [ctx] if not isinstance(ctx, Leer) else []
        teile = [x.rstrip("*") for x in p.strip().split("/")]
        if p.startswith("/"):
            knoten, teile = [self.wurzel], teile[2:]
        else:
            knoten = [ctx]
        for t in teile:
            if t == "..":
                knoten = [x for x in (self.hoch(k) for k in knoten) if x is not None]
            else:
                knoten = [c for k in knoten for c in kinder(k, t)]
        return knoten

    def instanzen(self, kontext):
        knoten = [self.wurzel]
        for t in [x for x in kontext.split("/") if x]:
            neu = []
            for k in knoten:
                neu.extend(kinder(k, t) or [Leer(k)])
            knoten = neu
        return knoten

    def felder(self, ctx, arg):
        _, p, mit, _ = arg
        es = [e for e in self.gehe(ctx, p) if angegeben(e)]
        if mit is not None:
            es = [e for e in es if self.eval(self.eltern[e], mit) is True]
        return es

    def eval(self, ctx, e):
        art = e[0]
        if art == "und":
            return self.eval(ctx, e[1]) is True and self.eval(ctx, e[2]) is True
        if art == "oder":
            return self.eval(ctx, e[1]) is True or self.eval(ctx, e[2]) is True
        if art == "lit":
            return e[1]
        if art == "heute":
            return self.heute
        if art == "referenzjahr":
            return self.referenzjahr
        if art == "ar":
            a, b = zahl(self.eval(ctx, e[2])), zahl(self.eval(ctx, e[3]))
            return None if a is None or b is None else {"*": a * b, "+": a + b, "-": a - b}[e[1]]
        if art == "wert":
            es = [x for x in self.gehe(ctx, e[1]) if angegeben(x)]
            return wert(es[0]) if es else None
        if art == "vgl":
            return vergleich(e[1], self.eval(ctx, e[2]), self.eval(ctx, e[3]))
        if art == "f":
            return FUNKTIONEN[e[1]](self, ctx, e[2])
        raise ValueError(art)


def datum(x):
    if isinstance(x, datetime.date):
        return x
    try:
        return datetime.datetime.strptime(x, "%d.%m.%Y").date()
    except (TypeError, ValueError):
        return None


def zahl(x):
    if isinstance(x, Decimal):
        return x
    try:
        return Decimal(x)
    except (TypeError, InvalidOperation):
        return None


def vergleich(op, a, b):
    """A comparison with a value that is not given is false (the rules test presence themselves)."""
    if a is None or b is None:
        return False
    if isinstance(a, bool) or isinstance(b, bool):
        a, b = [x if isinstance(x, bool) else {"true": True, "false": False, "1": True}.get(x) for x in (a, b)]
        if a is None or b is None:
            return False
    elif isinstance(a, datetime.date) or isinstance(b, datetime.date) or (datum(a) and datum(b)):
        a, b = datum(a), datum(b)
    elif isinstance(a, Decimal) or isinstance(b, Decimal) or (zahl(a) is not None and zahl(b) is not None):
        a, b = zahl(a), zahl(b)
    if a is None or b is None:
        return False
    return {"==": a == b, "!=": a != b, "<": a < b, ">": a > b, "<=": a <= b, ">=": a >= b}[op]


def _je_arg(f):
    return lambda a, ctx, args: f([bool(a.felder(ctx, x)) for x in args])


def _anzahl(f):
    return lambda a, ctx, args: f(sum(len(a.felder(ctx, x)) for x in args))


def _kontext(f):
    return lambda a, ctx, args: f([any(not isinstance(k, Leer) for k in a.gehe(ctx, x[1])) for x in args])


def _werte(a, ctx, arg):
    return [wert(e) for e in a.felder(ctx, arg)]


def _bereich(a, ctx, args):
    v = _werte(a, ctx, args[0])
    s, n = int(args[1][1]), int(args[2][1])
    return v[0][s - 1:s - 1 + n] if v else None


def _datumsteil(teil):
    """Part of a date field, of Heute, or (year) of a field that holds only the year (JJJJ)."""

    def f(a, ctx, args):
        if args[0][1] == "Heute":
            d = a.heute
        else:
            v = _werte(a, ctx, args[0])
            if v and teil == "year" and re.fullmatch(r"\d{4}", v[0]):
                return Decimal(v[0])
            d = datum(v[0]) if v else None
        if not d:
            return None
        return Decimal((d.month + 2) // 3 if teil == "quarter" else getattr(d, teil))

    return f


def _summe(a, ctx, args):
    return sum((zahl(v) or Decimal(0) for x in args for v in _werte(a, ctx, x)), Decimal(0))


FUNKTIONEN = {
    "FeldAngegeben": _je_arg(all),
    "FeldNichtAngegeben": _je_arg(lambda g: not any(g)),
    "KeinFeldAngegeben": _je_arg(lambda g: not any(g)),
    "MindestensEinFeldAngegeben": _je_arg(any),
    "AlleFelderAngegeben": _je_arg(all),
    "NichtAlleFelderOderKeinFeldAngegeben": _je_arg(lambda g: not all(g)),
    "FelderNichtGemeinsamAngegeben": _je_arg(lambda g: any(g) and not all(g)),
    "NichtGenauEinFeldAngegeben": _anzahl(lambda n: n != 1),
    "MehrAlsEinFeldAngegeben": _anzahl(lambda n: n > 1),
    "AnzahlAngegebenerFelder": _anzahl(Decimal),
    "AnzahlAngegebenerKontexte": lambda a, ctx, args: Decimal(
        sum(1 for x in args for k in a.gehe(ctx, x[1]) if not isinstance(k, Leer))
    ),
    "KontextAngegeben": _kontext(all),
    "KontextNichtAngegeben": _kontext(lambda g: not any(g)),
    "KeinKontextAngegeben": _kontext(lambda g: not any(g)),
    "MindestensEinKontextAngegeben": _kontext(any),
    "AlleKontexteAngegeben": _kontext(all),
    "Summe": _summe,
    "BereichAlsString": _bereich,
    "TagAusDatum": _datumsteil("day"),
    "MonatAusDatum": _datumsteil("month"),
    "JahrAusDatum": _datumsteil("year"),
    "QuartalAusDatum": _datumsteil("quarter"),
    "Laenge": lambda a, ctx, args: (lambda v: Decimal(len(v[0])) if v else None)(_werte(a, ctx, args[0])),
    "FeldWertInWerteListe": lambda a, ctx, args: any(v in [x[1] for x in args[1:]] for v in _werte(a, ctx, args[0])),
    "FeldWertNichtInWerteListe": lambda a, ctx, args: any(
        v not in [x[1] for x in args[1:]] for v in _werte(a, ctx, args[0])
    ),
    "MindestensEinFeldWertInWerteListe": lambda a, ctx, args: any(
        v in args[0][3] for v in _werte(a, ctx, args[0])
    ),
    "FeldWerteNichtEindeutig": lambda a, ctx, args: len(_werte(a, ctx, args[0])) != len(set(_werte(a, ctx, args[0]))),
}


class Regelwerk:
    """The rules of the sheets "<datenart> - ..." of a Jahresdokumentation, names resolved by its
    Kontexte and Felder; or the given rules `liste` with names taken as they are. `referenzjahr` is the
    year of the Datenartversion (UStVA)."""

    def __init__(self, ods, datenart, liste=None, referenzjahr=None):
        self.regeln, self.offen, self.referenzjahr = [], [], referenzjahr
        pfade = bekannte_pfade(ods, datenart) if liste is None else None
        for kontext, code, art, bedingung, text in regeln(ods, datenart) if liste is None else liste:
            try:
                baum = Parser(bedingung).ganz()
                self.regeln.append((kontext, code, art, baum if pfade is None else aufloesen(baum, kontext, pfade, datenart)))
            except SyntaxError as e:
                self.offen.append(f"{code} ({e})")
        self.n = len(self.regeln) + len(self.offen)

    def pruefen(self, wurzel, heute):
        """(Fehler codes, Hinweis codes) in sheet order, each once."""
        a = Auswertung(wurzel, heute, self.referenzjahr)
        fehler, hinweise = {}, {}
        for kontext, code, art, baum in self.regeln:
            for ctx in a.instanzen(kontext):
                if a.eval(ctx, baum) is True:
                    (fehler if art == "Fehler" else hinweise)[code] = None
                    break
        return list(fehler), list(hinweise)


# ---------------------------------------------------------------- driver


def heute():
    h = os.environ.get("DECUMA_HEUTE")
    return datetime.date.fromisoformat(h) if h else datetime.date.today()


class Pruefer:
    def __init__(self):
        if not os.path.isdir(CACHE):
            raise RuntimeError(f"cache {CACHE} missing: run scripts/orakel/elsterfse-pruefen.sh --setup")
        if baum_hash() != BAUM_SHA256:
            raise RuntimeError(f"files in {CACHE} differ from the pinned ones: run --setup again")
        self.schema = Schema()
        self.regelwerke = {d: Regelwerk(pfad(d, "ods"), d) for d in DATENARTEN}

    def urteil(self, xml_bytes):
        """('schema', reason) | ('regeln', fehler, hinweise)"""
        try:
            doc = ET.fromstring(xml_bytes)
        except ET.ParseError as e:
            return ("schema", f"not well-formed: {e}")
        datenart = doc.findtext(f"{{{ELSTER_NS}}}TransferHeader/{{{ELSTER_NS}}}DatenArt")
        if doc.findtext(f"{{{ELSTER_NS}}}TransferHeader/{{{ELSTER_NS}}}Verfahren") != "ElsterFSE" or datenart not in DATENARTEN:
            return ("schema", f"not an ElsterFSE data set of {', '.join(DATENARTEN)}")
        grund = self.schema.fehler(datenart, xml_bytes)
        if grund:
            return ("schema", grund)
        fse = next((e for e in doc.iter() if lokal(e) == f"FsE_{datenart}"), None)
        wurzel = next((k for k in fse if lokal(k) == datenart), None) if fse is not None else None
        if wurzel is None:
            return ("schema", f"no Nutzdaten element FsE_{datenart}/{datenart}")
        return ("regeln", *self.regelwerke[datenart].pruefen(wurzel, heute()))


def ausgabe(datei, u):
    if u[0] == "schema":
        print(f"ABGELEHNT {datei}: schema\n  {u[1]}")
        return 1
    _, fehler, hinweise = u
    if hinweise:
        print(f"HINWEIS {datei}: {', '.join(hinweise)}")
    if fehler:
        print(f"ABGELEHNT {datei}: {', '.join(fehler)}")
        return 1
    print(f"OK {datei}")
    return 0


def mutieren(xml_bytes, m):
    """One change of a fixture (remove, set, insert_after; `path`: local names from the root element,
    "//Name/..." from the first element Name; a last step "@attr" an attribute). The prefixes stay: ERiC's
    reader wants the envelope in the default namespace."""
    from xml.dom import minidom

    doc = minidom.parseString(xml_bytes)
    kinder_ = lambda e, n: [k for k in e.childNodes if k.nodeType == k.ELEMENT_NODE and k.localName == n]
    eltern, teile = doc.documentElement, m["path"].split("/")
    if m["path"].startswith("//"):
        eltern = next(e for e in doc.getElementsByTagName("*") if e.localName == teile[2])
        teile = teile[3:]
    *weg, name = teile
    for t in weg:
        eltern = kinder_(eltern, t)[0]
    if name.startswith("@"):
        if m["change"] == "remove":
            eltern.removeAttribute(name[1:])
        else:
            eltern.setAttribute(name[1:], m["value"])
        return doc.toxml(encoding="UTF-8")
    ziel = kinder_(eltern, name)[0]
    if m["change"] == "remove":
        eltern.removeChild(ziel)
    elif m["change"] in ("set", "insert_after"):
        neu = ziel
        if m["change"] == "insert_after":
            neu = doc.createElementNS(ziel.namespaceURI, f"{ziel.prefix}:{m['element']}" if ziel.prefix else m["element"])
            eltern.insertBefore(neu, ziel.nextSibling)
            # A tuple's choice carries the context of the one beside it.
            if ziel.hasAttribute("contextRef"):
                neu.setAttribute("contextRef", ziel.getAttribute("contextRef"))
        while neu.firstChild:
            neu.removeChild(neu.firstChild)
        if m["value"]:
            neu.appendChild(doc.createTextNode(m["value"]))
    else:
        raise ValueError(m["change"])
    return doc.toxml(encoding="UTF-8")


def fixtures(datei, p):
    """Each fixture is an official sample (expect "ok") or one change to it (expect "schema" or the
    code of the Fehler or Hinweis the change must raise; the rules may report more)."""
    import tomllib

    with open(datei, "rb") as f:
        liste = tomllib.load(f)["fixture"]
    rc, ok = 0, 0
    saetze = {}
    for x in liste:
        with open(pfad(x["datenart"], "beispiel"), "rb") as f:
            saetze[x["id"]] = f.read()
        if "change" in x:
            saetze[x["id"]] = mutieren(saetze[x["id"]], dict(x, path=f"//{x['datenart']}/{x['path']}"))
    e3 = stufe3(saetze, heute())
    unterschiede = {}
    for x in liste:
        e = e3 and e3[1][x["id"]]
        try:
            u = p.urteil(saetze[x["id"]])
            unterschiede[x["id"]] = verbinden(u, e)[1]
        except (StopIteration, IndexError, KeyError, ValueError) as x_:
            u = ("fixture", f"change not applicable: {x_!r}")
        if u[0] == "regeln":
            ist = (", ".join(u[1]) or "ok") + (f"; Hinweis {', '.join(u[2])}" if u[2] else "")
            treffer = x["expect"] in u[1] + u[2] or (x["expect"] == "ok" and not u[1])
        else:
            ist, treffer = f"{u[0]}: {u[1]}", x["expect"] == u[0]
        if falsch := erwartet3(x, e):
            ist, treffer = f"{ist}; {falsch}", False
        ok += treffer
        rc |= not treffer
        print(f"{'PASS' if treffer else 'FAIL'} {x['id']} {x['expect']} ({ist})")
    for d, w in p.regelwerke.items():
        if w.offen:
            print(f"not interpreted ({d}): {'; '.join(w.offen)}")
    print(
        f"elsterfse fixtures: {ok} passed, {len(liste) - ok} failed; rules interpreted: "
        + ", ".join(f"{d} {len(w.regeln)} of {w.n}" for d, w in p.regelwerke.items())
    )
    stufe3_zeilen(e3, unterschiede, len(liste))
    return rc


# ---------------------------------------------------------------- stage 3 (shared with elster-pruefen.py)

STUFE3 = "stage 3 ERiC plausibility (ERIC_VALIDIERE)"


def stufe3(daten, tag):
    """{name: bytes} through eric-pruefen.py in its own process (native library, no network) on the day
    `tag`: (release, {name: verdict}), or None without library or Hersteller-ID."""
    if not daten:
        return None
    with tempfile.TemporaryDirectory(prefix="decuma-stufe3-") as t:
        pfade = {}
        for i, (n, b) in enumerate(daten.items()):
            pfade[n] = os.path.join(t, f"{i}.xml")
            with open(pfade[n], "wb") as f:
                f.write(b)
        skript = os.path.join(os.path.dirname(os.path.abspath(__file__)), "eric-pruefen.py")
        p = subprocess.run(
            [sys.executable, "-I", skript, "--json", *pfade.values()],
            env=dict(os.environ, DECUMA_HEUTE=tag.isoformat()), capture_output=True, text=True,
        )  # fmt: skip
        try:
            j = json.loads(p.stdout)
        except ValueError:
            raise RuntimeError(f"stage 3: exit {p.returncode}: {p.stdout[-500:]}") from None
    return None if "skipped" in j else (j["release"], {n: j["urteile"][x] for n, x in pfade.items()})


def verbinden(u, e, teilweise=False):
    """The verdict of stages 1 and 2 (`u`) with that of stage 3 (`e`, None: not run): (verdict, what the
    stages see differently). `teilweise`: stage 2 interprets only some of the official rules."""
    if e is None or e["art"] == "skipped":
        return u, []
    diff = []
    if u[0] == "schema":
        return u, [] if e["art"] == "fehler" else ["stage 1 rejects the schema, ERiC accepts"]
    eigene, amtlich = set(u[1] + u[2]), set(e["fehler"] + e["hinweise"])
    # ERiC stops at the structure of a data set before its rules.
    if eigene - amtlich:
        diff.append("only stage 2: " + ", ".join(sorted(eigene - amtlich)))
    if amtlich - eigene and not teilweise:
        diff.append("only ERiC: " + ", ".join(sorted(amtlich - eigene)))
    plus = lambda a, b: a + [x for x in b if x not in a]
    return ("regeln", plus(u[1], e["fehler"]), plus(u[2], e["hinweise"])), diff


def stufe3_zeilen(ergebnis, unterschiede, n):
    """The closing lines of stage 3: differences per file, then the summary."""
    for datei, d in unterschiede.items():
        for x in d:
            print(f"stage 2/3 differ {datei}: {x}")
    if ergebnis is None:
        print(f"{STUFE3}: {n} files skipped (needs Hersteller-ID)")
        return
    release, urteile = ergebnis
    z = lambda art: sum(e["art"] == art for e in urteile.values())
    print(
        f"{STUFE3}: ERiC {release}, {z('ok')} accepted, {z('fehler')} rejected, "
        f"{sum(bool(d) for d in unterschiede.values())} differ from stage 2"
    )
    if z("skipped"):
        print(f"{STUFE3}: {z('skipped')} skipped (needs ERiC 45)")


def erwartet3(x, e):
    """A fixture's expectation against stage 3: None when it holds or did not run. `stage3` of the fixture
    states a known difference."""
    soll = x.get("stage3", x["expect"])
    if e is None or e["art"] == "skipped":
        return None
    if soll == "ok":
        gut = e["art"] == "ok"
    elif soll == "schema":
        gut = e["art"] == "fehler"
    else:
        gut = soll in e["fehler"] + e["hinweise"]
    return None if gut else f"stage 3 {', '.join(e['fehler'] + e['hinweise']) or 'ok'}, expected {soll}"


def main(argv):
    try:
        if argv[:1] == ["--setup"]:
            setup(argv[1] if len(argv) > 1 else None)
            print(f"setup: {CACHE}")
            return 0
        p = Pruefer()
    except Exception as e:  # download, archive, checksum, cache, lxml/xmllint
        print(f"SETUP {e}")
        return 2
    if argv[:1] == ["--fixtures"]:
        return fixtures(argv[1], p)
    rc, daten = 0, {}
    for datei in argv:
        with open(datei, "rb") as f:
            daten[datei] = f.read()
    try:
        e3 = stufe3(daten, heute())
    except RuntimeError as e:
        print(f"SETUP {e}")
        return 2
    unterschiede = {}
    for datei, b in daten.items():
        e = e3 and e3[1][datei]
        u, unterschiede[datei] = verbinden(p.urteil(b), e)
        rc |= ausgabe(datei, u)
        for t in e["texte"] if e else []:
            print(f"  stage 3: {t}")
    stufe3_zeilen(e3, unterschiede, len(daten))
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
