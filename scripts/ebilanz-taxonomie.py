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
       ebilanz-taxonomie.py <dir> bezeichnungen <name>...  TOML entries (typ "bezeichnung") with the
                                                    German label of each position, for the screens
                                                    (regelwerk/abschluss-ebilanz_bezeichnung-*.toml)
"""
import hashlib, io, json, os, sys, urllib.request, zipfile
import xml.etree.ElementTree as ET

URL = "https://www.esteuer.de/download/taxonomie_20250618/german-gaap-taxonomy-v6.9-2025-04-01-xbrl.zip"
SHA256 = "accd62202d73c036910fee118b30730f0392934afc9730617788e30a0480df87"
G = "de-gaap-ci-2025-04-01"
XL = "{http://www.w3.org/1999/xlink}"


def fetch(d):
    import ssl
    # esteuer.de sends a wrong intermediate certificate (kb e-bilanz-xbrl-instanz.md, Quellen); the
    # checksum is the proof of the file.
    data = urllib.request.urlopen(URL, context=ssl._create_unverified_context()).read()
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
                    anforderung[c] = x.text
                if x.tag.endswith("typeOperatingResult") and x.text == "UKV":
                    anforderung[c] = (anforderung.get(c) or "") + " (UKV)"
                if x.tag.endswith("legalFormKSt") and x.text == "false":
                    anforderung[c] = (anforderung.get(c) or "") + " (nicht KSt)"
    xsd = ET.parse(os.path.join(p, f"{G}.xsd")).getroot()
    attr = {e.get("name"): (e.get("{http://www.xbrl.org/2003/instance}periodType"), e.get("{http://www.xbrl.org/2003/instance}balance")) for e in xsd if e.get("name")}
    return labels, eltern, anforderung, attr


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
    elif cmd == "regeldaten":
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
