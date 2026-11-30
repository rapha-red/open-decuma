#!/usr/bin/env python3
"""Reads the official E-Bilanz taxonomy (never committed) to derive mapping rows of
regelwerk/abschluss-ebilanz-*.toml from the taxonomy itself (kb jahresabschluss/e-bilanz-taxonomie.md,
"Was ein Mapping ... enthalten muss").

Usage: ebilanz-taxonomie.py <dir> fetch             downloads 6.9 into <dir>, checks the SHA-256
       ebilanz-taxonomie.py <dir> suche <text>      positions whose German label contains <text>
       ebilanz-taxonomie.py <dir> position <name>   label, parent and weight, period, balance, requirement
       ebilanz-taxonomie.py <dir> kinder <name>     the calculation children of a position
       ebilanz-taxonomie.py <dir> positionen <out.json>  the calculation tree of Bilanz and GuV for the
                                                    run (written outside the repository, e.g. target/)
       ebilanz-taxonomie.py <dir> regeldaten <leaf>...  TOML entries (typ "position") of the leaves,
                                                    their ancestors and the Mussfelder beside them
                                                    (identifiers and structure, never a label)
       ebilanz-taxonomie.py <dir> mussfelder        TOML entries (typ "position") that bring the Mussfelder
                                                    of a Körperschaft in the rule data in line with the
                                                    taxonomy (GuV GKV): the missing ones, and those with the
                                                    wrong mark (`supersedes`); run in the repository root
       ebilanz-taxonomie.py <dir> bezeichnungen <name>...  the whole file
                                                    regelwerk/abschluss-ebilanz_bezeichnung-*.toml: the
                                                    notice of XBRL Deutschland e.V., the header and one
                                                    entry (typ "bezeichnung") with the German label of
                                                    each position, unchanged

The taxonomy is (c) XBRL Deutschland e.V.; its terms (Disclaimer, in the package) allow use, copies and
edited versions when every copy keeps the original notice and an edited version says so. What this
script writes into the repository carries both (VERMERK); regelwerk-pruefen refuses taxonomy data
without the notice.
"""
import hashlib, io, json, os, sys, urllib.request, zipfile
import xml.etree.ElementTree as ET

URL = "https://www.esteuer.de/download/taxonomie_20250618/german-gaap-taxonomy-v6.9-2025-04-01-xbrl.zip"
SHA256 = "accd62202d73c036910fee118b30730f0392934afc9730617788e30a0480df87"
# GlobalSign GCC R46 DV TLS CA 2025, issued by a root of the system's store (openssl verify, 2026-11-30).
ZWISCHEN = "http://secure.globalsign.com/cacert/gsgccr46dvtlsca2025.crt"
ZWISCHEN_SHA256 = "b59410f367b986e98e53a9789a6580553a74be515211d9f6ecb6e8a11e83aeaa"
G = "de-gaap-ci-2025-04-01"
# The notice of every file of the package, unchanged, and what the extract is.
VERMERK = "# (c) XBRL Deutschland e.V. - see http://www.xbrl.de"
TERMS = "http://www.xbrl.de/taxonomies/2025-04-01/XBRL-de_Disclaimer.pdf"
XL = "{http://www.w3.org/1999/xlink}"


def fetch(d):
    import ssl
    # esteuer.de sends the wrong intermediate certificate (kb e-bilanz-xbrl-instanz.md, Quellen). The right
    # one, named in its server certificate (AIA), is fetched and pinned; the connection is verified as any other.
    der = urllib.request.urlopen(ZWISCHEN, timeout=60).read()
    if hashlib.sha256(der).hexdigest() != ZWISCHEN_SHA256:
        sys.exit("checksum of the intermediate certificate differs")
    ctx = ssl.create_default_context()
    ctx.load_verify_locations(cadata=der)
    data = urllib.request.urlopen(URL, context=ctx, timeout=600).read()
    if hashlib.sha256(data).hexdigest() != SHA256:
        sys.exit("checksum differs")
    zipfile.ZipFile(io.BytesIO(data)).extractall(d)


def links(path, arc):
    t = ET.parse(path).getroot()
    out = []
    for link in t:
        locs = {l.get(XL + "label"): l.get(XL + "href", "").split("#")[-1].replace("de-gaap-ci_", "") for l in link if l.tag.endswith("}loc")}
        res = {l.get(XL + "label"): l for l in link if not l.tag.endswith("}loc") and not l.tag.endswith("Arc")}
        for a in link:
            if a.tag.endswith(arc):
                out.append((locs.get(a.get(XL + "from")), locs.get(a.get(XL + "to")) or res.get(a.get(XL + "to")), a))
    return out


def lade(d):
    p = os.path.join(d, G)
    labels = {}
    for c, r, _ in links(os.path.join(p, f"{G}-label-de.xml"), "labelArc"):
        if r is not None and not isinstance(r, str) and r.get(XL + "role", "").endswith("/label"):
            labels[c] = r.text
    eltern = {}
    for f in ("balanceSheet", "incomeStatement", "appropriationProfits"):
        for a, b, arc in links(os.path.join(p, f"{G}-calculation-{f}.xml"), "calculationArc"):
            eltern[b] = (a, arc.get("weight"))
    anforderung = {}
    for c, r, _ in links(os.path.join(p, f"{G}-reference-fiscal.xml"), "referenceArc"):
        if r is not None and not isinstance(r, str):
            for x in r:
                if x.tag.endswith("fiscalRequirement"):
                    anforderung[c] = x.text + anforderung.get(c, "")
                if x.tag.endswith("typeOperatingResult") and x.text == "UKV":
                    anforderung[c] = (anforderung.get(c) or "") + " (UKV)"
            # Leitfaden B.4.2: a Körperschaft reports a position marked legalFormKSt or with no legal form.
            formen = {x.tag.split("}")[1]: x.text for x in r if "legalForm" in x.tag}
            if formen and formen.get("legalFormKSt") != "true":
                anforderung[c] = (anforderung.get(c) or "") + " (nicht KSt)"
    xsd = ET.parse(os.path.join(p, f"{G}.xsd")).getroot()
    attr = {e.get("name"): (e.get("{http://www.xbrl.org/2003/instance}periodType"), e.get("{http://www.xbrl.org/2003/instance}balance")) for e in xsd if e.get("name")}
    return labels, eltern, anforderung, attr


def mussfelder(d, eltern, anf, attr):
    """The entries of the Nachtrag (see the usage): every Mussfeld of the report parts Bilanz, GuV (GKV) and
    Ergebnisverwendung a Körperschaft reports (Leitfaden B.4.2, B.14.2.2), by presentation linkbase."""
    import glob, tomllib

    soll = set()
    for teil in ("balanceSheet", "incomeStatement", "appropriationProfits"):
        for l in ET.parse(os.path.join(d, G, f"{G}-presentation-{teil}.xml")).getroot().iter():
            n = l.get(XL + "href", "").split("#")[-1].replace("de-gaap-ci_", "") if l.tag.endswith("}loc") else None
            a = anf.get(n) or ""
            if a.startswith(("Mussfeld", "Summenmussfeld")) and "(nicht KSt)" not in a and "(UKV)" not in a:
                soll.add(n)
    ist = {}
    for f in sorted(glob.glob("regelwerk/abschluss-ebilanz-*.toml") + glob.glob("regelwerk/abschluss-ebilanz_nachtrag_*.toml")):
        with open(f, "rb") as h:
            ist.update({e["schluessel"]: e for e in tomllib.load(h)["eintrag"] if e.get("typ") == "position"})
    for n in sorted(soll):
        e = eltern.get(n)
        while e and e[0] not in ist:
            soll.add(e[0])
            e = eltern.get(e[0])
    falsch = {n for n, e in ist.items() if e["mussfeld"] != (n in soll)}
    return sorted((soll - set(ist)) | falsch), falsch, soll


def main():
    d, cmd, *arg = sys.argv[1:]
    if cmd == "fetch":
        return fetch(d)
    labels, eltern, anf, attr = lade(d)
    zeig = lambda n: print(n, "|", labels.get(n), "| parent", eltern.get(n), "|", attr.get(n), "|", anf.get(n))
    if cmd == "suche":
        for n, l in labels.items():
            if l and arg[0].lower() in l.lower():
                zeig(n)
    elif cmd == "position":
        zeig(arg[0])
    elif cmd == "positionen":
        out = []
        for n, (p, w) in sorted(eltern.items()):
            a = anf.get(n) or ""
            if "(UKV)" in a:
                continue
            per, bal = attr.get(n, (None, None))
            l = labels.get(n) or ""
            out.append({
                "name": n, "eltern": p, "gewicht": int(float(w)), "soll": bal == "debit",
                "mussfeld": a.startswith(("Mussfeld", "Summenmussfeld")) and "(nicht KSt)" not in a,
                "auffang": "nicht zuordenbar" in l or "ohne Zuordnung" in l,
            })
        for wurzel in ("bs.ass", "bs.eqLiab", "is.netIncome"):
            out.append({"name": wurzel, "eltern": None, "gewicht": 1, "soll": attr[wurzel][1] == "debit", "mussfeld": True, "auffang": False})
        os.makedirs(os.path.dirname(os.path.abspath(arg[0])), exist_ok=True)
        json.dump(out, open(arg[0], "w"))
    elif cmd == "mussfelder":
        namen, falsch, soll = mussfelder(d, eltern, anf, attr)
        for n in namen:
            p, w = eltern.get(n, (None, None))
            per, bal = attr.get(n)
            l = labels.get(n) or ""
            muss = n in soll and (anf.get(n) or "").startswith(("Mussfeld", "Summenmussfeld"))
            z = [f'schluessel = "{n}"', 'typ = "position"']
            z += [f'eltern = "{p}"', f"gewicht = {int(float(w))}"] if p else []
            z += [f'seite = "{"soll" if bal == "debit" else "haben"}"', f'stichtag = {"true" if per == "instant" else "false"}']
            z += [f'mussfeld = {"true" if muss else "false"}']
            z += ["auffang = true"] if "nicht zuordenbar" in l or "ohne Zuordnung" in l else []
            z += ["supersedes = true"] if n in falsch else []
            print("[[eintrag]]", *z, "", sep="\n")
    elif cmd == "regeldaten":
        # The file that takes these entries carries the notice in its header (VERMERK).
        print(VERMERK)
        # Identifiers and structure only (parent, weight, side, period, Mussfeld, catch-all): no
        # label of the taxonomy enters the repository.
        noetig = {}
        for leaf in arg:
            n = leaf
            while n:
                noetig[n] = True
                p = eltern.get(n)
                n = p[0] if p else None
        # Mussfelder directly beside a used position, for the NIL of the run.
        for n, (p, w) in eltern.items():
            a = anf.get(n) or ""
            if p in noetig and a.startswith("Mussfeld") and "(nicht KSt)" not in a and "(UKV)" not in a:
                noetig.setdefault(n, False)
        for n in sorted(noetig):
            p, w = eltern.get(n, (None, None))
            per, bal = attr.get(n, (None, None))
            a = anf.get(n) or ""
            l = labels.get(n) or ""
            print("[[eintrag]]")
            print(f'schluessel = "{n}"')
            print('typ = "position"')
            if p:
                print(f'eltern = "{p}"')
                print(f"gewicht = {int(float(w))}")
            print(f'seite = "{"soll" if bal == "debit" else "haben"}"')
            print(f'stichtag = {"true" if per == "instant" else "false"}')
            print(f'mussfeld = {"true" if a.startswith(("Mussfeld", "Summenmussfeld")) and "(nicht KSt)" not in a else "false"}')
            if "nicht zuordenbar" in l or "ohne Zuordnung" in l:
                print("auffang = true")
            print()
    elif cmd == "bezeichnungen":
        print(VERMERK)
        print("# Edited extract (role labels only, converted to TOML, labels unchanged), used under the XBRL Deutschland")
        print(f"# e.V. terms ({TERMS}), not under the repository licence.")
        print("#")
        print("# The German labels of the E-Bilanz positions (taxonomy 6.9, label linkbase de-gaap-ci-2025-04-01-label-de.xml,")
        print("# role label) for the screens: the E-Bilanz, its Freigabe and the refusals name a position by its label;")
        print("# the data file keeps the identifier. One entry per position of abschluss-ebilanz-2025-01-01.toml and per")
        print("# fact of the Betriebsvermögensvergleich, written by scripts/ebilanz-taxonomie.py bezeichnungen.")
        print("# kb jahresabschluss/e-bilanz-taxonomie.md, kb legal/oeffentliche-daten-und-nutzungsrechte.md.")
        print('art = "abschluss"\nkennung = "ebilanz_bezeichnung"\ngueltig_ab = 2025-01-01\ngueltig_bis = 2026-12-31\n')
        print(f'[quelle]\nurl = "{URL}"\nabgerufen_am = 2026-11-26\n')
        print("[verifikation]\nquelle = true\nzweite_ableitung = false\ngolden_tests = false\n")
        for n in arg:
            print("[[eintrag]]")
            print(f'schluessel = "{n}"')
            print('typ = "bezeichnung"')
            print(f"bezeichnung = {json.dumps(labels[n], ensure_ascii=False)}")
            print()
    elif cmd == "kinder":
        for n, (p, w) in eltern.items():
            if p == arg[0]:
                zeig(n)


main()
