#!/bin/sh
# Runs the official open validators (oracles) on e-invoice files, locally (https://decuma.de/en/docs/developers/verification).
#   *.xml  KoSIT validator with the XRechnung validator configuration
#   *.pdf  Mustang CLI (ZUGFeRD / Factur-X: PDF/A through veraPDF, embedded XML)
# Usage: e-rechnung-pruefen.sh <file.xml|file.pdf> [...]
# Prints "OK <file>" or "ABGELEHNT <file>: <rule ids>" per file; for an accepted XML file also
# "MELDUNGEN <file>: <n>", the number of errors and warnings in the validator's report.
# Exit: 0 all accepted, 1 at least one rejected, 2 usage or setup error.
# Needs curl, sha256sum, and java (11 or newer) or docker (scripts/orakel/README.md).
set -eu

# Pinned artefacts: bump version, URL and SHA-256 together (README.md).
KOSIT_JAR=validator-1.6.3-standalone.jar
KOSIT_URL=https://github.com/itplr-kosit/validator/releases/download/v1.6.3/$KOSIT_JAR
KOSIT_SHA=799e64befca97d4080e03608c80b85dd5a5ecc5f4ae4f35d1116ec2855b9a7c9
CONF=xrechnung-3.0.2-validator-configuration-2026-08-31
CONF_URL=https://github.com/itplr-kosit/validator-configuration-xrechnung/releases/download/v2026-08-31/$CONF.zip
CONF_SHA=2530cd107c414511c5d0462ec10f886910395abfca820db82e83d70bf01221a8
MUSTANG_JAR=Mustang-CLI-2.26.0.jar
MUSTANG_URL=https://github.com/ZUGFeRD/mustangproject/releases/download/core-2.26.0/$MUSTANG_JAR
MUSTANG_SHA=42d7868cb68264874a7b8cab4c3587b03b23ccc7cd72373da917f66758bb9736
# eclipse-temurin:21-jre-alpine, used only when no java is on the PATH
IMAGE=eclipse-temurin@sha256:5d7689f47d670aca766b9503a70bccc2d73b4eb9221ae8f714ae958313c4ce70
# C1 only and serial GC: these runs are short, start-up dominates
JOPTS="-XX:TieredStopAtLevel=1 -XX:+UseSerialGC -Xmx1g -Dfile.encoding=UTF-8"

skript=$(sha256sum <"$0" | cut -d' ' -f1)
die() { echo "e-rechnung-pruefen: $*" >&2; exit 2; }
[ $# -ge 1 ] || die "usage: $0 <file.xml|file.pdf> [...]"

CACHE=${XDG_CACHE_HOME:-$HOME/.cache}/decuma-orakel
mkdir -p "$CACHE"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
mkdir "$WORK/in" "$WORK/out"

# Download once, verify on every run. TLS verification stays on.
fetch() { # url sha256 name
    if ! echo "$2  $CACHE/$3" | sha256sum -c - >/dev/null 2>&1; then
        curl -fsSL --proto '=https' -o "$CACHE/$3.part" "$1" || die "download failed: $1"
        echo "$2  $CACHE/$3.part" | sha256sum -c - >/dev/null 2>&1 || die "checksum mismatch: $3"
        mv "$CACHE/$3.part" "$CACHE/$3"
    fi
}

# Runtime: local java, otherwise a throwaway container without network.
if command -v java >/dev/null 2>&1; then
    C=$CACHE; W=$WORK
    run() { "$@"; }
else
    command -v docker >/dev/null 2>&1 || die "neither java nor docker found"
    # An empty client config keeps a broken credential helper out of a public pull.
    docker image inspect "$IMAGE" >/dev/null 2>&1 ||
        DOCKER_CONFIG=$WORK/out docker pull -q "$IMAGE" >/dev/null || die "cannot pull $IMAGE"
    C=/c; W=/w
    run() { docker run --rm --network none -u "$(id -u):$(id -g)" -v "$CACHE:/c:ro" -v "$WORK:/w" "$IMAGE" "$@"; }
fi

# Verdict cache (as ebilanz-pruefen.sh): a verdict is reused only while the file, the pinned
# validators and configuration and this script are byte-equal; DECUMA_ORAKEL_FRISCH=1 validates all.
# Last line: "cache: N cached, M validated", so a cached run is never silently green.
VCACHE=$CACHE/e-rechnung-verdicts
mkdir -p "$VCACHE"
basis="kosit $KOSIT_SHA conf $CONF_SHA mustang $MUSTANG_SHA script $skript"
key() { printf '%s file %s' "$basis" "$(sha256sum <"$1" | cut -d' ' -f1)" | sha256sum | cut -d' ' -f1; }
cached() { [ "${DECUMA_ORAKEL_FRISCH:-0}" != 1 ] && [ -s "$VCACHE/$(key "$1")" ]; }

# Copy inputs to neutral names: any path works, also inside the container.
n=0; xmls=; pdfs=
for f in "$@"; do
    [ -r "$f" ] || die "cannot read $f"
    n=$((n + 1))
    cached "$f" && continue
    case $f in
        *.[xX][mM][lL]) cp "$f" "$WORK/in/$n.xml"; xmls="$xmls $W/in/$n.xml" ;;
        *.[pP][dD][fF]) cp "$f" "$WORK/in/$n.pdf"; pdfs="$pdfs $n" ;;
        *) die "neither .xml nor .pdf: $f" ;;
    esac
done

if [ -n "$xmls" ]; then
    fetch "$KOSIT_URL" "$KOSIT_SHA" "$KOSIT_JAR"
    fetch "$CONF_URL" "$CONF_SHA" "$CONF.zip"
    if [ ! -f "$CACHE/$CONF/scenarios.xml" ]; then
        rm -rf "$CACHE/$CONF.tmp"
        if command -v unzip >/dev/null 2>&1; then
            unzip -q "$CACHE/$CONF.zip" -d "$CACHE/$CONF.tmp"
        elif command -v docker >/dev/null 2>&1; then
            docker run --rm --network none -u "$(id -u):$(id -g)" -v "$CACHE:/c" \
                "$IMAGE" unzip -q "/c/$CONF.zip" -d "/c/$CONF.tmp"
        else
            die "need unzip (or docker) to unpack $CONF.zip"
        fi
        mv "$CACHE/$CONF.tmp" "$CACHE/$CONF"
    fi
    # One JVM for all XML files: start-up costs seconds, a file about 0.5 s.
    # The validator exits non-zero on a rejection; the reports decide.
    # shellcheck disable=SC2086  # JOPTS and xmls are word lists
    run java $JOPTS -jar "$C/$KOSIT_JAR" -s "$C/$CONF/scenarios.xml" -r "$C/$CONF" \
        -o "$W/out" $xmls >"$WORK/kosit.log" 2>&1 || true
fi
[ -z "$pdfs" ] || fetch "$MUSTANG_URL" "$MUSTANG_SHA" "$MUSTANG_JAR"

ids() { sort -u | paste -sd, - | sed 's/,/, /g'; }
rc=0; n=0; c=0; v=0
for f in "$@"; do
    n=$((n + 1))
    if cached "$f"; then
        c=$((c + 1)); u=$(cat "$VCACHE/$(key "$f")")
        case $u in
            OK*) echo "OK $f"; m=${u#OK}; [ -z "$m" ] || echo "MELDUNGEN $f:$m" ;;
            *) echo "ABGELEHNT $f: ${u#ABGELEHNT: }"; rc=1 ;;
        esac
        continue
    fi
    v=$((v + 1))
    case $f in
        *.[xX][mM][lL])
            r=$WORK/out/$n-report.xml
            # Acceptance is <rep:accept> or <rep:reject> inside <rep:assessment>.
            if grep -q '<rep:accept>' "$r" 2>/dev/null; then
                m=$(grep -oE '<rep:message [^>]*level="(error|warning)"' "$r" | wc -l)
                echo "OK $m" >"$VCACHE/$(key "$f")"; echo "OK $f"; echo "MELDUNGEN $f: $m"; continue
            fi
            if [ ! -f "$r" ]; then
                cat "$WORK/kosit.log" >&2; why="no report (validator output above)"
            else
                why=$(grep -o '<rep:message [^>]*level="error"[^>]*>' "$r" |
                    sed -n 's/.* code="\([^"]*\)".*/\1/p' | ids)
                grep -q '<rep:noScenarioMatched' "$r" && why="no scenario matched${why:+, $why}"
            fi ;;
        *)
            r=$WORK/out/$n-mustang.xml
            # shellcheck disable=SC2086
            run java $JOPTS -jar "$C/$MUSTANG_JAR" --no-notices --disable-file-logging \
                --action validate --source "$W/in/$n.pdf" >"$r" 2>"$WORK/mustang.log" || true
            # The last <summary status="valid|invalid"/> is the overall result.
            s=$(grep -o '<summary status="[a-z]*"' "$r" | tail -n 1)
            if [ "$s" = '<summary status="valid"' ]; then echo OK >"$VCACHE/$(key "$f")"; echo "OK $f"; continue; fi
            [ -s "$r" ] || cat "$WORK/mustang.log" >&2
            # Rule id in brackets where there is one, else Mustang's message type and text.
            why=$(grep -E '<(error|exception) ' "$r" | sed -n \
                -e 's/.*>\[\([A-Za-z0-9-]*\)\].*/\1/p' -e t \
                -e 's/.* type="\([0-9]*\)"[^>]*>\([^<]*\)<.*/\1 \2/p' | ids) ;;
    esac
    echo "ABGELEHNT $f: ${why:-no rule id, see the report}"
    # Only a verdict from a report is kept, never a failed run.
    [ -s "$r" ] && [ -n "$why" ] && echo "ABGELEHNT: $why" >"$VCACHE/$(key "$f")"
    rc=1
done
echo "cache: $c cached, $v validated"
exit $rc
