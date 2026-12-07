#!/usr/bin/env python3
"""eric-pruefen.py: stage 3 of the ELSTER oracles: plausibility by ERiC, the official library, WITHOUT
sending (EBV-8 of the Entwicklerhandbuch, Tabelle 6-2: ERIC_PRUEFE_HINWEISE + ERIC_VALIDIERE, no
certificate).

Needs (both from the environment, neither ever in the repository, an image, a file or a log of ours):
  DECUMA_ERIC_HOME             the unpacked library, the directory holding lib/libericapi.so; the gate and
                               the test transmission take only the pinned release (RELEASE below), the other
                               calls any, so that a release can be compared with the one before
  DECUMA_ELSTER_HERSTELLER_ID  our own Hersteller-ID; put into the data set in memory only (HerstellerID,
                               Kz09 of the UStVA) and removed from every text this script prints
Without one of them: `stage 3 ERiC plausibility (ERIC_VALIDIERE): N files skipped (needs Hersteller-ID)`.

No network: before the library is loaded the process moves into an empty network namespace
(unshare CLONE_NEWUSER | CLONE_NEWNET) and checks that a connection is impossible; otherwise it stops.
ERiC's log goes to a temporary directory that is deleted at the end.
`Heute` of the date rules is DECUMA_HEUTE (YYYY-MM-DD) as in stage 2: a preloaded shim (built with cc in
the temporary directory) shifts the clock of this process only.

Usage (python -I; scripts/orakel/eric-pruefen.sh):
  eric-pruefen.py <file.xml> [...]   `OK <file>`, `ABGELEHNT <file>: <codes>` (`schema`: the reader refused
        it) and `HINWEIS <file>: <codes>`, each code explained on the next lines; a data set whose plugin
        the library does not have is `SKIPPED <file>: skipped (no plugin)`
  eric-pruefen.py --json <file.xml> [...]   the same as one JSON object (for the other oracles)
  eric-pruefen.py --gate   the level-3 gate: every record of target/orakel/eric/<Datenart>-<Jahr>/ (written by
        the case suite with DECUMA_ORAKEL=1), with one seeded error per Datenart that must be rejected; one
        line per Datenart and form year, then the record line (commit, library release, date)
Exit 0: all accepted; 1: a file rejected (a seeded error accepted); 2: the library cannot be used; 3: a
file skipped.
"""
import collections
import ctypes
import datetime
import functools
import glob
import hashlib
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

# The release every oracle and the test transmission use; the one place to change with a new release
# (README, "A new release of ERiC").
RELEASE = "45.2.6.0"
DOKU_SHA256 = "2ebe351667ed5b320c9dd00eec4cc08eacc0d119d985e33ff2025e495fc98507"  # ERiC-<release>-Dokumentation.zip
JAR_SHA256 = "f444804ff6865ac01d499dc43eab410ea3e2ca26799909e73388b7844e8eb3b7"  # ERiC-<release>-Linux-x86_64.jar
LIB_SHA256 = "b22c0a20146c7d58cf2c6d05dcd64d6e94defbf6bf15de2fcb1f99f29e5df2b9"  # tree_hash of the lib/ of the jar
DOKU_URL = f"https://download.elster.de/download/eric/eric_{RELEASE.split('.')[0]}/ERiC-{RELEASE}-Dokumentation.zip"

STUFE = "stage 3 ERiC plausibility (ERIC_VALIDIERE)"
OHNE_ID = STUFE + ": {} files skipped (needs Hersteller-ID)"
E = "{http://www.elster.de/elsterxml/schema/v11}"
A = "{*}"  # namespace of the return buffer: 1.1 or 1.2 by release
# The flags of EBV-8 and the return codes (ericdef.h, eric_fehlercodes.h).
VALIDIERE, HINWEISE = 1 << 1, 1 << 7
OK, PRUEF_FEHLER, RC_HINWEISE, UNBEKANNT = 0, 610001002, 610001003, 610001042
# The reader's verdicts on the structure, one name with stage 1.
SCHEMA = (610301006, 610301200)
TAXONOMIEN = {"2024-04-01": "6.8", "2025-04-01": "6.9", "2026-04-01": "6.10"}

SHIM = r"""#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdlib.h>
#include <sys/time.h>
#include <time.h>
static time_t d(void){const char*s=getenv("DECUMA_ZEITVERSATZ");return s?atoll(s):0;}
int clock_gettime(clockid_t c,struct timespec*t){
  int(*f)(clockid_t,struct timespec*)=dlsym(RTLD_NEXT,"clock_gettime");int r=f(c,t);
  if(!r&&c==CLOCK_REALTIME)t->tv_sec+=d();return r;}
int gettimeofday(struct timeval*restrict t,void*restrict z){
  struct timespec s;int r=clock_gettime(CLOCK_REALTIME,&s);t->tv_sec=s.tv_sec;t->tv_usec=s.tv_nsec/1000;return r;}
time_t time(time_t*t){struct timespec s;clock_gettime(CLOCK_REALTIME,&s);if(t)*t=s.tv_sec;return s.tv_sec;}
"""


def vorhanden():
    home = os.environ.get("DECUMA_ERIC_HOME", "")
    return bool(os.environ.get("DECUMA_ELSTER_HERSTELLER_ID")) and os.path.isfile(os.path.join(home, "lib", "libericapi.so"))


@functools.cache
def gepinnt():
    """The library named by DECUMA_ERIC_HOME is the pinned release, with all its plugins."""
    return tree_hash(os.path.join(os.environ["DECUMA_ERIC_HOME"], "lib")) == LIB_SHA256


def tree_hash(root):
    """SHA-256 over the sorted lines "path sha256" of the files below root."""
    lines = []
    for folder, _, files in os.walk(root):
        for name in files:
            p = os.path.join(folder, name)
            with open(p, "rb") as f:
                lines.append(f"{os.path.relpath(p, root)} {hashlib.file_digest(f, 'sha256').hexdigest()}")
    return hashlib.sha256("\n".join(sorted(lines)).encode()).hexdigest()


def ohne_netz():
    """An empty network namespace for this process; proves it before any native code is loaded."""
    os.unshare(os.CLONE_NEWUSER | os.CLONE_NEWNET)
    if [n for _, n in socket.if_nameindex()] not in ([], ["lo"]):
        raise RuntimeError("the network namespace has an interface")
    for ziel in (("1.1.1.1", 443), ("127.0.0.1", 9)):
        s = socket.socket()
        s.settimeout(2)
        try:
            s.connect(ziel)
        except OSError as e:
            if e.errno != 101:  # ENETUNREACH
                raise RuntimeError(f"the network is not unreachable: {e}")
        else:
            raise RuntimeError("the network is reachable")
        finally:
            s.close()


def mit_datum(tmp):
    """Starts this script again with the clock moved to DECUMA_HEUTE; None when the clock is right."""
    h = os.environ.get("DECUMA_HEUTE")
    if not h or "DECUMA_ZEITVERSATZ" in os.environ:
        return None
    versatz = (datetime.date.fromisoformat(h) - datetime.date.today()).days * 86400
    if versatz == 0:
        return None
    c, so = os.path.join(tmp, "zeit.c"), os.path.join(tmp, "zeit.so")
    with open(c, "w") as f:
        f.write(SHIM)
    subprocess.run(["cc", "-shared", "-fPIC", "-o", so, c, "-ldl"], check=True, capture_output=True)
    env = dict(os.environ, LD_PRELOAD=so, DECUMA_ZEITVERSATZ=str(versatz), DECUMA_LAUF=datetime.date.today().isoformat())
    return subprocess.run([sys.executable, "-I", os.path.abspath(__file__), *sys.argv[1:]], env=env).returncode


class Eric:
    def __init__(self, log):
        home = os.environ["DECUMA_ERIC_HOME"]
        self.id = os.environ["DECUMA_ELSTER_HERSTELLER_ID"].strip()
        if not re.fullmatch(r"\d{5}", self.id):
            raise RuntimeError("DECUMA_ELSTER_HERSTELLER_ID is not five digits")
        lib = os.path.join(os.path.abspath(home), "lib")
        self.plugins = os.path.join(lib, "plugins")
        self.api = ctypes.CDLL(os.path.join(lib, "libericapi.so"))
        self.api.EricRueckgabepufferErzeugen.restype = ctypes.c_void_p
        self.api.EricRueckgabepufferInhalt.restype = ctypes.c_char_p
        self.api.EricRueckgabepufferInhalt.argtypes = [ctypes.c_void_p]
        self.api.EricRueckgabepufferFreigeben.argtypes = [ctypes.c_void_p]
        self.api.EricHoleFehlerText.argtypes = [ctypes.c_int, ctypes.c_void_p]
        self.api.EricVersion.argtypes = [ctypes.c_void_p]
        self.api.EricBearbeiteVorgang.argtypes = [
            ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint32, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p,
        ]  # fmt: skip
        rc = self.api.EricInitialisiere(lib.encode(), log.encode())
        if rc:
            raise RuntimeError(f"EricInitialisiere {rc}")

    def puffer(self, ruf):
        """(return code, text of a fresh return buffer)"""
        p = self.api.EricRueckgabepufferErzeugen()
        try:
            rc = ruf(p)
            return rc, (self.api.EricRueckgabepufferInhalt(p) or b"").decode("utf-8", "replace").replace(self.id, "<ID>")
        finally:
            self.api.EricRueckgabepufferFreigeben(p)

    def release(self):
        """The pinned release, else that it is another one; the number of libericapi.so in brackets. Each
        library carries the build it was last built in, so EricVersion does not name the package."""
        _, xml = self.puffer(self.api.EricVersion)
        m = re.search(r"<Name>libericapi\.so</Name>\s*<Produktversion>([^<]*)<", xml)
        api = m[1].strip().replace(", ", ".") if m else "?"
        return f"{RELEASE} (libericapi {api})" if gepinnt() else f"not the pinned {RELEASE} (libericapi {api})"

    def mit_id(self, daten):
        """The data set with our own Hersteller-ID, in memory only."""
        daten = re.sub(rb"(<(?:\w+:)?(?:HerstellerID|Kz09)>)\s*\d{5}\s*(?:<!--.*?-->\s*)?(</)", lambda m: m[1] + self.id.encode() + m[2], daten)
        return daten

    def urteil(self, daten):
        """{art: ok|fehler|skipped, fehler, hinweise, texte, datenart}; a code is the official
        FachlicheFehlerId, `schema` or ERiC's return code."""
        try:
            version, plugin, datenart = datenartversion(daten)
        except (ET.ParseError, ValueError) as e:
            return dict(art="fehler", fehler=["schema"], hinweise=[], texte=[str(e)], datenart="?")
        rc, xml = self.puffer(
            lambda p: self.api.EricBearbeiteVorgang(self.mit_id(daten), version.encode(), VALIDIERE | HINWEISE, None, None, p, None)
        )
        u = dict(art="ok", fehler=[], hinweise=[], texte=[], datenart=datenart)
        if rc == UNBEKANNT and not os.path.exists(os.path.join(self.plugins, f"libcheck{plugin}.so")):
            return dict(u, art="skipped", texte=[f"{version}: skipped (no plugin)"])
        if rc not in (OK, PRUEF_FEHLER, RC_HINWEISE):
            _, text = self.puffer(lambda p: self.api.EricHoleFehlerText(rc, p))
            code = "schema" if rc in SCHEMA else str(rc)
            return dict(u, art="fehler", fehler=[code], texte=[f"{code}: {rc} {text}", *meldungen(xml)])
        wurzel = ET.fromstring(xml) if xml.strip() else ET.Element("leer")
        for art, name, kennung in (("fehler", "FehlerRegelpruefung", "FachlicheFehlerId"), ("hinweise", "Hinweis", "FachlicheHinweisId")):
            for e in wurzel.iterfind(f".//{A}{name}"):
                w = lambda n: (e.findtext(A + n) or "").strip()
                code = w(kennung)
                if code not in u[art]:
                    u[art].append(code)
                ort = " ".join(x for x in (w("Feldidentifikator"), w("SemantischerIndex"), w("Mehrfachzeilenindex")) if x)
                zeile = f"{code} {w('RegelName')} [{ort}] {' '.join(w('Text').split())}"
                if zeile not in u["texte"]:
                    u["texte"].append(zeile)
        if rc == PRUEF_FEHLER:
            u["art"] = "fehler"
            u["fehler"] = u["fehler"] or ["610001002"]
        return u

    def ende(self):
        self.api.EricBeende()


def meldungen(xml):
    return [" ".join(xml.split())] if xml.strip() else []


def datenartversion(daten):
    """(datenartVersion, plugin, Datenart) of a data set, from its envelope and Nutzdaten."""
    doc = ET.fromstring(daten)
    verfahren = doc.findtext(f"{E}TransferHeader/{E}Verfahren")
    art = doc.findtext(f"{E}TransferHeader/{E}DatenArt")
    kern = doc.find(f"{E}DatenTeil/{E}Nutzdatenblock/{E}Nutzdaten/*")
    v = kern.get("version", "") if kern is not None else ""
    if (verfahren, art) == ("ElsterAnmeldung", "UStVA"):
        return f"UStVA_{v}", f"UStVA_{v}", f"UStVA-{v}"
    if (verfahren, art) == ("ElsterExtern", "ZMDO"):
        return "ZMDO", "ZMDO", "ZMDO"
    if (verfahren, art) == ("ElsterErklaerung", "ESt"):
        return f"ESt_{v}", f"ESt_{v}", f"ESt-{v}"
    if verfahren == "ElsterFSE":
        return f"ElsterFSE_{art}_{v}", f"ElsterFSE_{v[:4]}", f"{art}-{v}"
    if (verfahren, art) == ("ElsterBilanz", "Bilanz"):
        m = re.search(rb"de-gcd-(\d{4}-\d\d-\d\d)", daten)
        t = TAXONOMIEN.get(m[1].decode()) if m else None
        if t is None:
            raise ValueError(f"taxonomy {m[1].decode() if m else 'missing'} not known here")
        return f"Bilanz_{t}", f"Bilanz_{t.replace('.', '_')}", f"Bilanz-{t}"
    raise ValueError(f"Verfahren/DatenArt {verfahren}/{art} not checked here")


def ausgabe(datei, u):
    if u["art"] == "skipped":
        print(f"SKIPPED {datei}: {u['texte'][0]}")
        return 3
    if u["hinweise"]:
        print(f"HINWEIS {datei}: {', '.join(u['hinweise'])}")
    print(f"ABGELEHNT {datei}: {', '.join(u['fehler'])}" if u["art"] == "fehler" else f"OK {datei}")
    for t in u["texte"]:
        print(f"  {t}")
    return 1 if u["art"] == "fehler" else 0


def lesen(datei):
    with open(datei, "rb") as f:
        return f.read()


# ---------------------------------------------------------------- level-3 gate

SAETZE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "target", "orakel", "eric")
# Per Datenart one change that breaks a documented rule (Jahresdokumentation) and its official code.
GESAET = {
    "UStVA": (rb"<Kz83>[^<]*</Kz83>", b"", "110085064"),
    "KapG": (rb"<FragebogenTyp>[^<]*</FragebogenTyp>", b"", "180000001"),
    "EUn": (rb"<FragebogenTyp>[^<]*</FragebogenTyp>", b"", "180000001"),
    "Bilanz": (rb"(<ebilanz:stichtag>)\d{8}", rb"\g<1>20250101", "170205022"),
    "ESt": (rb"<E0102102>[^<]*</E0102102>", b"", "1037"),
}


def gate(e):
    """Items 1, 2 and 4 of the level-3 gate; one line per Datenart and form year."""
    if not gepinnt():
        print(f"SETUP stage 3: DECUMA_ERIC_HOME is not the pinned release {RELEASE}")
        return 2
    ordner = sorted(o for o in glob.glob(os.path.join(SAETZE, "*")) if os.path.isdir(o))
    if not ordner:
        print("SETUP stage 3: no records; run scripts/test.sh level3 (the case suite writes them)")
        return 2
    summe = collections.Counter()
    for o in ordner:
        name, n, codes, hinweise = os.path.basename(o), collections.Counter(), collections.Counter(), collections.Counter()
        erster = None
        for d in sorted(glob.glob(os.path.join(o, "*.xml"))):
            u = e.urteil(lesen(d))
            n[u["art"]] += 1
            codes.update(u["fehler"])
            hinweise.update(u["hinweise"])
            if u["art"] == "ok":
                erster = erster or d
            elif u["art"] == "fehler":
                print(f"ABGELEHNT {os.path.relpath(d, SAETZE)}: {', '.join(u['fehler'])}")
                for t in u["texte"]:
                    print(f"  {t}")
        muster, neu, soll = GESAET.get(name.rsplit("-", 1)[0], (None, None, None))
        if n["skipped"] and not n["ok"] + n["fehler"]:
            gesaet = "not run"
        elif erster is None or muster is None:
            gesaet, n["instrument"] = "FAILED (no accepted record or no seeded error)", 1
        else:
            daten = lesen(erster)
            falsch = re.sub(muster, neu, daten, count=1)
            u = e.urteil(falsch)
            gut = falsch != daten and u["art"] == "fehler" and soll in u["fehler"]
            gesaet = f"rejected with {soll}" if gut else f"FAILED ({u['art']}: {', '.join(u['fehler'])}, expected {soll})"
            n["instrument"] += not gut
        summe += n
        je = lambda c: ", ".join(f"{k} x{v}" for k, v in sorted(c.items())) or "-"
        print(
            f"level 3 {name}: {sum(n[k] for k in ('ok', 'fehler', 'skipped'))} records, {n['ok']} accepted, {n['fehler']} rejected ({je(codes)}), "
            f"Hinweise {je(hinweise)}, {n['skipped']} skipped (no plugin); seeded error: {gesaet}"
        )
    git = lambda *a: subprocess.run(["git", "-C", os.path.dirname(SAETZE), *a], capture_output=True, text=True).stdout.strip()
    print(
        f"level 3: {summe['ok']} accepted, {summe['fehler']} rejected, {summe['skipped']} skipped, {summe['instrument']} seeded errors not rejected; "
        f"commit {git('rev-parse', '--short=9', 'HEAD')}{' + changes' if git('status', '--porcelain', '-uno') else ''}, "
        f"ERiC {e.release()}, run on {datetime.date.today() if 'DECUMA_ZEITVERSATZ' not in os.environ else os.environ['DECUMA_LAUF']}, "
        f"Heute {os.environ.get('DECUMA_HEUTE', 'today')}, no network, nothing sent"
    )
    return 1 if summe["fehler"] + summe["instrument"] else 3 if summe["skipped"] else 0


def main(argv):
    als_json = argv[:1] == ["--json"]
    dateien = argv[1:] if als_json else argv
    if not vorhanden() and argv == ["--gate"]:
        print("level 3: skipped (needs Hersteller-ID)")
        return 0
    if not vorhanden():
        print(json.dumps({"skipped": "needs Hersteller-ID"}) if als_json else OHNE_ID.format(len(dateien)))
        return 0
    tmp = tempfile.mkdtemp(prefix="decuma-eric-")
    try:
        rc = mit_datum(tmp)
        if rc is not None:
            return rc
        ohne_netz()
        e = Eric(tmp)
        try:
            if argv == ["--gate"]:
                return gate(e)
            urteile = {d: e.urteil(lesen(d)) for d in dateien}
            if als_json:
                print(json.dumps(dict(release=e.release(), urteile=urteile)))
                return 0
            codes = [ausgabe(d, u) for d, u in urteile.items()]
            n = collections.Counter(codes)
            print(f"{STUFE}: ERiC {e.release()}, {n[0]} accepted, {n[1]} rejected, {n[3]} skipped (no plugin), no network")
            return 1 if n[1] else 3 if n[3] else 0
        finally:
            e.ende()
    except (OSError, RuntimeError, subprocess.CalledProcessError) as x:
        print(f"SETUP stage 3: {x}")
        return 2
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
