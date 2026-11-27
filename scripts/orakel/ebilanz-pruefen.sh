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
# Verdict cache (outside the repo, ~/.cache/decuma-orakel/ebilanz-verdicts): a verdict is
# reused only while the file, the Arelle version, the taxonomy package and this script are byte-equal;
# a changed input always re-runs. Last line: "cache: N cached, M validated", so a cached run is never
# silently green. DECUMA_ORAKEL_FRISCH=1 validates every file again (release).
set -uo pipefail
skript=$(sha256sum <"$0" | cut -d' ' -f1)
cd "$(dirname "$0")/../.."
ARELLE_VERSION=2.47.5
TAX_SHA256=accd62202d73c036910fee118b30730f0392934afc9730617788e30a0480df87
# DECUMA_ARELLE, else arelleCmdLine next to the shared oracle Python (DECUMA_ORAKEL_PYTHON), else on the PATH.
venv_arelle=${DECUMA_ORAKEL_PYTHON:+$(dirname "$DECUMA_ORAKEL_PYTHON")/arelleCmdLine}
arelle=${DECUMA_ARELLE:-$( [ -x "${venv_arelle:-}" ] && echo "$venv_arelle" || command -v arelleCmdLine || true)}
[ -x "$arelle" ] || { echo "SETUP Arelle $ARELLE_VERSION not installed (pip install arelle-release==$ARELLE_VERSION, or DECUMA_ARELLE)"; exit 2; }
# The version from the installed package's metadata (no Python start per call), else --version.
meta=$(ls -d "$(dirname "$(head -1 "$arelle" | sed -n 's/^#!//p')")"/../lib/python*/site-packages/arelle_release-*.dist-info 2>/dev/null | head -1)
v=${meta:+$(basename "$meta" .dist-info)} v=${v#arelle_release-}
[ -n "$v" ] || v=$("$arelle" --version 2>&1 | grep -o '[0-9]\+\.[0-9]\+\.[0-9]\+' | head -1)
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
[ "$paket.sha256" -nt "$paket" ] || sha256sum <"$paket" | cut -d' ' -f1 >"$paket.sha256"
cache=${XDG_CACHE_HOME:-$HOME/.cache}/decuma-orakel/ebilanz-verdicts
mkdir -p "$cache"
# The pinned taxonomy checksum (ebilanz-taxonomie.py verifies the fetch), not the local zip's: the
# zip carries file times, so every fresh clone missed the cache and re-ran Arelle (about 20 s a file).
# A taxonomy from DECUMA_EBILANZ_TAXONOMIE is not verified here: then the zip's checksum.
basis="arelle $v taxonomy $([ -z "${DECUMA_EBILANZ_TAXONOMIE:-}" ] && echo "$TAX_SHA256" || cat "$paket.sha256") script $skript"
rc=0 cached=0 validated=0
for f in "$@"; do
  key=$(printf '%s file %s' "$basis" "$(sha256sum <"$f" | cut -d' ' -f1)" | sha256sum | cut -d' ' -f1)
  if [ "${DECUMA_ORAKEL_FRISCH:-0}" != 1 ] && [ -s "$cache/$key" ]; then
    urteil=$(cat "$cache/$key") cached=$((cached + 1))
  else
    validated=$((validated + 1)) ok=1
    urteil=$(rahmen "$f")
    if [ -z "$urteil" ]; then
      out=$("$arelle" --file "$f" --packages "$paket" --validate --calc=xbrl21 \
        --internetConnectivity=offline --logLevel=warning --logFormat='%(messageCode)s %(message)s' 2>&1) || ok=0
      urteil=$(printf '%s\n' "$out" | grep -E '^[A-Za-z0-9_.:-]+ ' | grep -v -E '^(info|INFO)' | awk '{print $1}' | sort -u | paste -sd, -)
    fi
    # Only a verdict of a run that ended normally is kept.
    [ "$ok" = 1 ] && printf '%s\n' "$urteil" >"$cache/$key"
  fi
  if [ -z "$urteil" ]; then echo "OK $f"; else echo "ABGELEHNT $f: $urteil"; rc=1; fi
done
echo "cache: $cached cached, $validated validated"
exit $rc
