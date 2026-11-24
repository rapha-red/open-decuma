#!/bin/sh
# Proves that a container image holds no file of ERiC (ADR 0009: its licence forbids passing it
# on, so operators fetch it themselves). Lists every path of the image's file system and fails on
# the names ERiC ships: the libraries lib<name>.so (ericapi, ericmtapi, ericxerces, otto,
# eSigner), the plugins libcheck<Datenart>_<Jahr>.so, the plugin data commonData, the headers
# eric*.h, and any file or directory whose name starts with "eric".
#   scripts/image-ohne-eric.sh decuma:local
set -eu
c=$(docker create "$1")
trap 'docker rm -f "$c" >/dev/null' EXIT
paths=$(docker export "$c" | tar -t)
# Without the binary in the list the image was not read; an empty list must not pass.
echo "$paths" | grep -qx 'usr/local/bin/decuma' || { echo "could not list the files of $1"; exit 1; }
found=$(echo "$paths" | grep -iE \
  '(^|/)(lib)?(eric|otto|esigner|check[a-z]+_[0-9]{4})[^/]*\.(so|dll|dylib)[.0-9]*$|(^|/)commondata(/|$)|(^|/)eric[^/]*/?$' || true)
if [ -n "$found" ]; then
  echo "ERiC files in $1:"
  echo "$found"
  exit 1
fi
echo "no ERiC file in $1 ($(echo "$paths" | wc -l) paths checked)"
