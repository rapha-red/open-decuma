#!/usr/bin/env bash
# XBRL check of the file for the Unternehmensregister with Arelle against the HGB taxonomy 6.9 of
# XBRL Deutschland e.V. (kb verwaltung/offenlegung-feststellung-transparenzregister.md, "Inhalt und
# Format der Datei für das Unternehmensregister"): XBRL 2.1, the XML Schema of the taxonomy and its
# Calculation Linkbase. Not the platform's own check (its footnote schema is not public); a file it
# accepts is not said to pass that.
#
# Usage: scripts/orakel/offenlegung-pruefen.sh <instance.xml> [...]
# One line per file: "OK <file>" or "ABGELEHNT <file>: <message codes>"; first line: tool, taxonomy
# checksum and date. Exit 0 all accepted, 1 a file rejected, 2 setup missing.
# Needs Arelle 2.47.5 (venv of DECUMA_ORAKEL_PYTHON, or DECUMA_ARELLE). The taxonomy is fetched from
# xbrl.de into target/offenlegung (checksum), never committed.
# Verdict cache as in ebilanz-pruefen.sh (~/.cache/decuma-orakel/offenlegung-verdicts): reused only
# while the file, the Arelle version, the pinned taxonomy and this script are byte-equal (Arelle takes
# about 20 s a file). Last line: "cache: N cached, M validated"; DECUMA_ORAKEL_FRISCH=1 validates all.
set -uo pipefail
skript=$(sha256sum <"$0" | cut -d' ' -f1)
cd "$(dirname "$0")/../.."
ARELLE_VERSION=2.47.5
URL=https://www.xbrl.de/german-gaap-taxonomy-v6.9-2025-04-01.zip
TAX_SHA256=4c2572b438e7c1b04119d2c6363bc9b07605ddb1a14731dec10a3a0900d7bfc9
venv_arelle=${DECUMA_ORAKEL_PYTHON:+$(dirname "$DECUMA_ORAKEL_PYTHON")/arelleCmdLine}
arelle=${DECUMA_ARELLE:-$( [ -x "${venv_arelle:-}" ] && echo "$venv_arelle" || command -v arelleCmdLine || true)}
[ -x "$arelle" ] || { echo "SETUP Arelle $ARELLE_VERSION not installed (pip install arelle-release==$ARELLE_VERSION, or DECUMA_ARELLE)"; exit 2; }
d=${DECUMA_OFFENLEGUNG_TAXONOMIE:-target/offenlegung}
zip=$d/hgb-6.9.zip
mkdir -p "$d"
if [ ! -f "$zip" ] || [ "$(sha256sum <"$zip" | cut -d' ' -f1)" != "$TAX_SHA256" ]; then
  curl -sfL -m 600 -o "$zip" "$URL" || { echo "SETUP taxonomy not fetched"; exit 2; }
  [ "$(sha256sum <"$zip" | cut -d' ' -f1)" = "$TAX_SHA256" ] || { echo "SETUP taxonomy checksum differs"; exit 2; }
fi
echo "Arelle $ARELLE_VERSION, HGB taxonomy 6.9 sha256 $TAX_SHA256, $(date -u +%Y-%m-%d)"
cache=${XDG_CACHE_HOME:-$HOME/.cache}/decuma-orakel/offenlegung-verdicts
mkdir -p "$cache"
rc=0 cached=0 validated=0
for f in "$@"; do
  key=$(printf 'arelle %s taxonomy %s script %s file %s' "$ARELLE_VERSION" "$TAX_SHA256" "$skript" "$(sha256sum <"$f" | cut -d' ' -f1)" | sha256sum | cut -d' ' -f1)
  if [ "${DECUMA_ORAKEL_FRISCH:-0}" != 1 ] && [ -s "$cache/$key" ]; then
    urteil=$(cat "$cache/$key") cached=$((cached + 1))
  else
    validated=$((validated + 1)) ok=1
    out=$("$arelle" --file "$f" --packages "$zip" --validate --calc=xbrl21 \
      --internetConnectivity=offline --logLevel=warning --logFormat='%(messageCode)s %(message)s' 2>&1) || ok=0
    urteil=$(printf '%s\n' "$out" | grep -E '^[A-Za-z0-9_.:-]+ ' | grep -v -E '^(info|INFO)' | awk '{print $1}' | sort -u | paste -sd, -)
    # Only a verdict of a run that ended normally is kept.
    [ "$ok" = 1 ] && printf '%s\n' "$urteil" >"$cache/$key"
    [ -n "$urteil" ] && printf '%s\n' "$out" | head -20 >&2
  fi
  if [ -z "$urteil" ]; then echo "OK $f"; else echo "ABGELEHNT $f: $urteil"; rc=1; fi
done
echo "cache: $cached cached, $validated validated"
exit $rc
