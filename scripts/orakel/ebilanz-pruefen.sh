#!/usr/bin/env bash
# XBRL check of E-Bilanz instances with Arelle against the official taxonomy 6.9 (kb
# jahresabschluss/e-bilanz-xbrl-instanz.md, "Was ein allgemeiner XBRL-Prozessor prüft"): XBRL 2.1,
# Dimensions, XML Schema of the taxonomy and the Calculation Linkbase. Not the official check
# (ERiC); a file it accepts is not said to pass that.
#
# Usage: scripts/orakel/ebilanz-pruefen.sh <instance.xml> [...]
# One line per file: "OK <file>" or "ABGELEHNT <file>: <rule or message codes>"; first line: tool,
# taxonomy checksum and date. Exit 0 all accepted, 1 a file rejected, 2 setup missing.
# Needs Arelle 2.47.5 (pip install arelle-release==2.47.5 into the venv of DECUMA_ORAKEL_PYTHON, or
# DECUMA_ARELLE=<path to arelleCmdLine>).
# The taxonomy is fetched by scripts/ebilanz-taxonomie.py (checksum) into target/ebilanz/tax,
# never committed; a local taxonomy package (zip next to it) maps http://www.xbrl.de/taxonomies/ onto it.
set -uo pipefail
cd "$(dirname "$0")/../.."
ARELLE_VERSION=2.47.5
TAX_SHA256=accd62202d73c036910fee118b30730f0392934afc9730617788e30a0480df87
# DECUMA_ARELLE, else arelleCmdLine next to the shared oracle Python (DECUMA_ORAKEL_PYTHON), else on the PATH.
venv_arelle=${DECUMA_ORAKEL_PYTHON:+$(dirname "$DECUMA_ORAKEL_PYTHON")/arelleCmdLine}
arelle=${DECUMA_ARELLE:-$( [ -x "${venv_arelle:-}" ] && echo "$venv_arelle" || command -v arelleCmdLine || true)}
[ -x "$arelle" ] || { echo "SETUP Arelle $ARELLE_VERSION not installed (pip install arelle-release==$ARELLE_VERSION, or DECUMA_ARELLE)"; exit 2; }
v=$("$arelle" --version 2>&1 | grep -o '[0-9]\+\.[0-9]\+\.[0-9]\+' | head -1)
[ "$v" = "$ARELLE_VERSION" ] || { echo "SETUP Arelle $v found, $ARELLE_VERSION pinned"; exit 2; }
tax=${DECUMA_EBILANZ_TAXONOMIE:-target/ebilanz/tax}
if [ ! -d "$tax/de-gaap-ci-2025-04-01" ]; then
  mkdir -p "$tax" && python3 scripts/ebilanz-taxonomie.py "$tax" fetch || { echo "SETUP taxonomy 6.9 not fetched"; exit 2; }
fi
mkdir -p "$tax/META-INF"
cat > "$tax/META-INF/catalog.xml" <<'X'
<?xml version="1.0" encoding="UTF-8"?>
<catalog xmlns="urn:oasis:names:tc:entity:xmlns:xml:catalog">
  <rewriteURI uriStartString="http://www.xbrl.de/taxonomies/" rewritePrefix="../"/>
</catalog>
X
cat > "$tax/META-INF/taxonomyPackage.xml" <<'X'
<?xml version="1.0" encoding="UTF-8"?>
<tp:taxonomyPackage xmlns:tp="http://xbrl.org/2016/taxonomy-package" xml:lang="de">
  <tp:identifier>urn:decuma:local:ebilanz-6.9</tp:identifier>
  <tp:name>E-Bilanz 6.9 (local)</tp:name>
  <tp:version>6.9</tp:version>
</tp:taxonomyPackage>
X
paket="$tax/../paket-6.9.zip"
[ -f "$paket" ] || python3 -I - "$tax" "$paket" <<'P'
import os, sys, zipfile
tax, out = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(out, "w") as z:
    for r, _, fs in os.walk(tax):
        for f in fs:
            p = os.path.join(r, f)
            z.write(p, os.path.join("ebilanz-6.9", os.path.relpath(p, tax)))
P
echo "Arelle $ARELLE_VERSION, taxonomy 6.9 sha256 $TAX_SHA256, $(date -u +%Y-%m-%d)"
# Before Arelle, which loads any well-formed XML without a finding: the file must be an XBRL instance
# (root xbrli:xbrl, Leitfaden B.5) referencing the GCD entry schema 6.9 and exactly one fiscal entry
# schema of 6.9, nothing else (Leitfaden B.3, B.14.3.1.14; kb jahresabschluss/e-bilanz-xbrl-instanz.md,
# "Zwei Module, zwei Einstiegsschemata"). Prints the named rule or nothing.
rahmen() {
  python3 -I - "$1" <<'P'
import re, sys
import xml.etree.ElementTree as ET
try:
    root = ET.parse(sys.argv[1]).getroot()
except (ET.ParseError, OSError):
    sys.exit(print("kein-xml"))
if root.tag != "{http://www.xbrl.org/2003/instance}xbrl":
    sys.exit(print("kein-xbrl-instanz"))
refs = [e.get("{http://www.w3.org/1999/xlink}href", "") for e in root.findall("{http://www.xbrl.org/2003/linkbase}schemaRef")]
t = "http://www.xbrl.de/taxonomies/"
gcd = t + "de-gcd-2025-04-01/de-gcd-2025-04-01-shell.xsd"
fiscal = re.compile(re.escape(t) + r"(de-(?:gaap-ci|bra|ins|fi|pi)-2025-04-01)/\1-shell(?:-staffelform)?-fiscal(?:-microbilg)?\.xsd")
if len(refs) != 2 or refs.count(gcd) != 1 or not any(fiscal.fullmatch(r) for r in refs):
    print("einstiegsschema")
P
}
rc=0
for f in "$@"; do
  regel=$(rahmen "$f")
  if [ -n "$regel" ]; then echo "ABGELEHNT $f: $regel"; rc=1; continue; fi
  out=$("$arelle" --file "$f" --packages "$paket" --validate --calc=xbrl21 \
    --internetConnectivity=offline --logLevel=warning --logFormat='%(messageCode)s %(message)s' 2>&1)
  codes=$(printf '%s\n' "$out" | grep -E '^[A-Za-z0-9_.:-]+ ' | grep -v -E '^(info|INFO)' | awk '{print $1}' | sort -u | paste -sd, -)
  if [ -z "$codes" ]; then echo "OK $f"; else echo "ABGELEHNT $f: $codes"; rc=1; fi
done
exit $rc
