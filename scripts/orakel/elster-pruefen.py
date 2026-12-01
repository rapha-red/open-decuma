#!/usr/bin/env python3
"""elster-pruefen.py: checks ELSTER data sets (documentation package of the pinned ERiC release, eric-pruefen.py) in three stages:

  UStVA (ElsterAnmeldung, 2025 to 2027; kb umsatzsteuer/rundung-und-berechnung-voranmeldung.md):
    1. the official XSD elster11_UStVA_<Jahr>_extern.xsd, envelope and Nutzdaten;
    2. the sheet "Anmeldungssteuern - Regeln" of Jahresdokumentation_UStVA_<Jahr>.ods, read at run
       time and interpreted by the rule engine of elsterfse-pruefen.py (same rule language).
  Zusammenfassende Meldung (ElsterExtern ZMDO, version 5): stage 1 only (elster11_Zm_000005_extern.xsd);
    its rules name logical fields, not XML paths, and are not interpreted here.
  E-Bilanz envelope (ElsterBilanz Bilanz, taxonomy 6.9; kb jahresabschluss/e-bilanz-xbrl-instanz.md,
  "Einbettung für ERiC und Übermittlung"):
    1. ebilanz_000002.xsd with the ELSTER header schemas; the XBRL instance inside is not validated
       here (a stand-in schema accepts any xbrli:xbrl): that is ebilanz-pruefen.sh (Arelle);
    2. of Jahresdokumentation_Bilanz_Taxonomie_6_9.ods the rules of "Header - Regeln", every rule
       of "Kontext - Regeln" that compares the envelope (ndh:) with the GCD data of the instance, and
       the rules of the Eröffnungsbilanz on its report parts and Steuernummer (EROEFFNUNG).
  3. ERiC plausibility without sending (eric-pruefen.py): with the library (DECUMA_ERIC_HOME) and our own
     Hersteller-ID; without them the last line says `stage 3 ... skipped (needs Hersteller-ID)`. A file is
     accepted when every stage that ran accepts it; a difference between stage 2 and 3 is a line
     `stage 2/3 differ <file>: ...` (for ZMDO and the E-Bilanz only what stage 2 alone reports).

Usage (python -I with lxml, the interpreter of DECUMA_ORAKEL_PYTHON; scripts/orakel/elster-pruefen.sh):
  elster-pruefen.py --setup [<ERiC-<release>-Dokumentation.zip>]   fetch (or take) the archive, check its
        pinned SHA-256, extract the files below into ${XDG_CACHE_HOME:-~/.cache}/decuma-orakel, drop it
  elster-pruefen.py <file.xml> [...]       `OK <file>`, `ABGELEHNT <file>: schema` (reason on the next
        line) or `ABGELEHNT <file>: <codes>`, `HINWEIS <file>: <codes>`
  elster-pruefen.py --fixtures <fixtures.toml>    official samples and changes: `PASS|FAIL <id> ...`
Exit 0: all accepted (all fixtures pass); 1: a file rejected (a fixture failed); 2: setup missing.
`Heute` of the date rules is DECUMA_HEUTE (YYYY-MM-DD; in --fixtures the file's `heute`), else today.
Nothing of the archive enters the repository or an image (ERiC licence).
"""
import datetime
import hashlib
import importlib.util
import io
import os
import re
import shutil
import sys
import urllib.request
import xml.etree.ElementTree as ET
import zipfile

# SHA-256 over the extracted files (sorted "path sha256" lines), checked on every run.
BAUM_SHA256 = "2210553a0044664c29da9dec7e6b1b3c99b3a7b25ee6c6c24999bc0a4d44ec51"
USTVA_JAHRE = ("2025", "2026", "2027")
NS = "{http://www.elster.de/elsterxml/schema/v11}"
GEBRAUCHT = re.compile(
    r"ElsterBasisSchema/Schema/.*"
    r"|Datenarten/ElsterAnmeldung/UStVA/(Schema/(%s)/.*|Beispiele/UStVA_(Df_|SoVZ_)?(%s)\.xml|Jahresdokumentation/Jahresdokumentation_UStVA_(%s)\.ods)"
    r"|Datenarten/ElsterExtern/ZMDO/(Schema/5/.*|Beispiele/.*\.xml)"
    r"|Datenarten/ElsterBilanz/Bilanz/(Schema/.*|Beispiele/Taxonomie_6_9/.*|Jahresdokumentation/Jahresdokumentation_Bilanz_Taxonomie_6_9\.ods)"
    % (("|".join(USTVA_JAHRE),) * 3)
)
# Stand-in for the XBRL instance schema (only the element xbrli:xbrl, content not checked): the
# envelope schema imports it from xbrl.org; the instance is checked by Arelle, not here.
XBRLI_STANDIN = b"""<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="http://www.xbrl.org/2003/instance">
  <xs:element name="xbrl"><xs:complexType><xs:sequence><xs:any processContents="skip" minOccurs="0" maxOccurs="unbounded"/></xs:sequence><xs:anyAttribute processContents="skip"/></xs:complexType></xs:element>
</xs:schema>"""

_spec = importlib.util.spec_from_file_location("regelmaschine", os.path.join(os.path.dirname(__file__), "elsterfse-pruefen.py"))
R = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(R)


CACHE = os.path.join(os.path.dirname(R.CACHE), f"elster-{R.P.RELEASE}")


def c(*teile):
    return os.path.join(CACHE, *teile)


# ---------------------------------------------------------------- E-Bilanz: envelope fields as one Kontext

GCD = "http://www.xbrl.de/taxonomies/de-gcd-"
NIL = "{http://www.w3.org/2001/XMLSchema-instance}nil"


def lokal(e):
    return e.tag.rsplit("}", 1)[-1]


def ins_datum(s):
    """Dates of the envelope (JJJJMMTT) and of the instance (xs:date) in the form the engine compares."""
    m = re.fullmatch(r"(\d{4})-?(\d{2})-?(\d{2})", s)
    return f"{m[3]}.{m[2]}.{m[1]}" if m else s


def bilanz_felder(doc):
    """The fields the envelope rules name, as children of one element: ndh:Empfaenger, ndh:Empfaenger_id,
    ndh:stichtag, gcd:<fact> (not inside genInfo.report.id.accordingTo), gcd:accordingTo_<fact> (inside
    it), gcd:<fact>.NIL (reported nil). A choice tuple's value is its chosen child's name after the
    tuple's name ("statementTypeTax.EB")."""
    h = ET.Element("Header")

    def feld(name, wert):
        ET.SubElement(h, name).text = wert

    ndh = doc.find(f"{NS}DatenTeil/{NS}Nutzdatenblock/{NS}NutzdatenHeader")
    emp = ndh.find(f"{NS}Empfaenger") if ndh is not None else None
    if emp is not None:
        feld("ndh:Empfaenger", (emp.text or "").strip())
        feld("ndh:Empfaenger_id", emp.get("id", ""))
    st = next((e for e in doc.iter() if lokal(e) == "stichtag"), None)
    if st is not None:
        feld("ndh:stichtag", ins_datum((st.text or "").strip()))
    xbrl = next((e for e in doc.iter() if e.tag == "{http://www.xbrl.org/2003/instance}xbrl"), None)
    if xbrl is None:
        return h

    def geh(e, im_according):
        for k in e:
            if not k.tag.startswith("{" + GCD):
                continue
            n = lokal(k)
            vor = "gcd:accordingTo_" if im_according else "gcd:"
            if k.get(NIL) == "true":
                feld(f"{vor}{n}.NIL", "1")
            elif len(k):
                for w in k:
                    if lokal(w).startswith(n + ".") and not len(w):
                        feld(f"{vor}{n}", lokal(w)[len(n) + 1:])
                        # The chosen child as a field of its own, given ("reportElements.GuV" announced).
                        if w.get(NIL) != "true" and not (w.text or "").strip():
                            feld(f"{vor}{lokal(w)}", "1")
                geh(k, im_according or n == "genInfo.report.id.accordingTo")
            elif (k.text or "").strip():
                feld(f"{vor}{n}", ins_datum(k.text.strip()))

    geh(xbrl, False)
    return h


# The Kontext - Regeln of the Bilanzart Eröffnungsbilanz (EB) that read only GCD fields of the report
# kind, its parts and the Steuernummer (kb jahresabschluss/e-bilanz-xbrl-instanz.md, "Eröffnungsbilanz"):
# Bilanz or "Eröffnungsbilanz ohne GuV" announced, no GuV, no Betriebsvermögensvergleich, "ohne GuV"
# only for an EB, Steuernummer or Bundesfinanzamtsnummer.
EROEFFNUNG = ("170405021", "170205021", "170405101", "170205028", "170205026")


def bilanz_regeln(ods):
    """Header - Regeln, the Kontext - Regeln that name an envelope field (ndh:) and those of EROEFFNUNG."""
    return R.regeln(ods, "Header") + [r for r in R.regeln(ods, "Kontext") if "ndh:" in r[3] or r[1] in EROEFFNUNG]


# ---------------------------------------------------------------- driver


class Pruefer:
    def __init__(self):
        if not os.path.isdir(CACHE):
            raise RuntimeError(f"cache {CACHE} missing: run scripts/orakel/elster-pruefen.sh --setup")
        if R.P.tree_hash(CACHE) != BAUM_SHA256:
            raise RuntimeError(f"files in {CACHE} differ from the pinned ones: run --setup again")
        from lxml import etree

        self.etree, self.schemata = etree, {}
        b = c("Datenarten", "ElsterBilanz", "Bilanz", "Jahresdokumentation", "Jahresdokumentation_Bilanz_Taxonomie_6_9.ods")
        self.bilanz = R.Regelwerk(b, "Kontext", liste=bilanz_regeln(b))
        self.ustva = {
            j: R.Regelwerk(c("Datenarten", "ElsterAnmeldung", "UStVA", "Jahresdokumentation", f"Jahresdokumentation_UStVA_{j}.ods"), "Anmeldungssteuern", referenzjahr=j)
            for j in USTVA_JAHRE
        }

    def schema(self, datei):
        if datei not in self.schemata:
            etree = self.etree

            class Standin(etree.Resolver):
                def resolve(self, url, pubid, context):
                    if url.endswith("xbrl-instance-2003-12-31.xsd"):
                        return self.resolve_string(XBRLI_STANDIN, context)

            parser = etree.XMLParser(no_network=True)
            parser.resolvers.add(Standin())
            self.schemata[datei] = etree.XMLSchema(etree.parse(datei, parser))
        return self.schemata[datei]

    def urteil(self, xml_bytes, heute):
        """('schema', reason) | ('regeln', fehler, hinweise)"""
        try:
            doc = ET.fromstring(xml_bytes)
        except ET.ParseError as e:
            return ("schema", f"not well-formed: {e}")
        art = (doc.findtext(f"{NS}TransferHeader/{NS}Verfahren"), doc.findtext(f"{NS}TransferHeader/{NS}DatenArt"))
        nutz = doc.find(f"{NS}DatenTeil/{NS}Nutzdatenblock/{NS}Nutzdaten")
        kern = nutz[0] if nutz is not None and len(nutz) else None
        if art == ("ElsterAnmeldung", "UStVA"):
            jahr = kern.get("version") if kern is not None else None
            if jahr not in USTVA_JAHRE:
                return ("schema", f"UStVA version {jahr} not among {', '.join(USTVA_JAHRE)}")
            xsd = c("Datenarten", "ElsterAnmeldung", "UStVA", "Schema", jahr, f"elster11_UStVA_{jahr}_extern.xsd")
        elif art == ("ElsterExtern", "ZMDO"):
            xsd = c("Datenarten", "ElsterExtern", "ZMDO", "Schema", "5", "elster11_Zm_000005_extern.xsd")
        elif art == ("ElsterBilanz", "Bilanz"):
            xsd = c("Datenarten", "ElsterBilanz", "Bilanz", "Schema", "ebilanz_000002.xsd")
        else:
            return ("schema", f"Verfahren/DatenArt {art} not checked here (UStVA, ZMDO, Bilanz)")
        s = self.schema(xsd)
        if not s.validate(self.etree.fromstring(xml_bytes)):
            return ("schema", str(s.error_log[0].message))
        if art[1] == "UStVA":
            return ("regeln", *self.ustva[jahr].pruefen(kern, heute))
        if art[1] == "Bilanz":
            return ("regeln", *self.bilanz.pruefen(bilanz_felder(doc), heute))
        return ("regeln", [], [])


def heute_aus(wert=None):
    h = wert or os.environ.get("DECUMA_HEUTE")
    return datetime.date.fromisoformat(h) if h else datetime.date.today()


def teilweise(daten):
    """Stage 2 interprets all rules of the UStVA, some of the E-Bilanz, none of the ZMDO."""
    return b">UStVA</" not in daten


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


def fixtures(datei, p):
    import tomllib

    with open(datei, "rb") as f:
        t = tomllib.load(f)
    heute = heute_aus(t.get("heute"))
    rc, ok = 0, 0
    saetze = {}
    for x in t["fixture"]:
        with open(c(x["sample"]), "rb") as f:
            saetze[x["id"]] = f.read()
        if "change" in x:
            saetze[x["id"]] = R.mutieren(saetze[x["id"]], x)
    e3 = R.stufe3(saetze, heute)
    unterschiede = {}
    for x in t["fixture"]:
        e, daten = e3 and e3[1][x["id"]], saetze[x["id"]]
        try:
            u = p.urteil(daten, heute)
            unterschiede[x["id"]] = R.verbinden(u, e, teilweise(daten))[1]
        except (StopIteration, KeyError, ValueError) as x_:
            u = ("fixture", f"change not applicable: {x_!r}")
        if u[0] == "regeln":
            ist = (", ".join(u[1]) or "ok") + (f"; Hinweis {', '.join(u[2])}" if u[2] else "")
            treffer = x["expect"] in u[1] + u[2] or (x["expect"] == "ok" and not u[1])
        else:
            ist, treffer = f"{u[0]}: {u[1]}", x["expect"] == u[0]
        if falsch := R.erwartet3(x, e):
            ist, treffer = f"{ist}; {falsch}", False
        ok += treffer
        rc |= not treffer
        print(f"{'PASS' if treffer else 'FAIL'} {x['id']} {x['expect']} ({ist})")
    offen = [o for w in [p.bilanz, *p.ustva.values()] for o in w.offen]
    if offen:
        print(f"not interpreted: {'; '.join(offen)}")
    print(
        f"elster fixtures: {ok} passed, {len(t['fixture']) - ok} failed; rules interpreted: Bilanz envelope "
        f"{len(p.bilanz.regeln)} of {p.bilanz.n}, "
        + ", ".join(f"UStVA {j} {len(w.regeln)} of {w.n}" for j, w in p.ustva.items())
        + "; ZMDO schema only"
    )
    R.stufe3_zeilen(e3, unterschiede, len(t["fixture"]))
    return rc


def main(argv):
    try:
        if argv[:1] == ["--setup"]:
            R.setup(CACHE, GEBRAUCHT.fullmatch, BAUM_SHA256, *argv[1:2])
            print(f"setup: {CACHE}")
            return 0
        p = Pruefer()
    except Exception as e:  # download, archive, checksum, cache, lxml
        print(f"SETUP {e}")
        return 2
    if argv[:1] == ["--fixtures"]:
        return fixtures(argv[1], p)
    rc, saetze = 0, {}
    for datei in argv:
        with open(datei, "rb") as f:
            saetze[datei] = f.read()
    try:
        e3 = R.stufe3(saetze, heute_aus())
    except RuntimeError as e:
        print(f"SETUP {e}")
        return 2
    unterschiede = {}
    for datei, daten in saetze.items():
        e = e3 and e3[1][datei]
        u, unterschiede[datei] = R.verbinden(p.urteil(daten, heute_aus()), e, teilweise(daten))
        rc |= ausgabe(datei, u)
        for z in e["texte"] if e else []:
            print(f"  stage 3: {z}")
    R.stufe3_zeilen(e3, unterschiede, len(saetze))
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
