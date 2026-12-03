#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# Publishes the SDKs of the checked-out release to crates.io, npm and PyPI, by hand, from a
# machine logged in to each registry (cargo login, npm login, ~/.pypirc). No CI runs this, and it is
# not run yet: the SDKs are installed from the repository (docs: developers/sdks).
#   scripts/release.sh check     package all three without publishing (dry run)
#   scripts/release.sh publish   publish all three; HEAD must carry the tag v<version>
# The version is the one of the OpenAPI document (scripts/sdk.sh check keeps them equal).
set -eu
cd "$(dirname "$0")/.."
version=$(python3 -c 'import json; print(json.load(open("openapi/openapi.json"))["info"]["version"])')
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
mode=${1:-}
case "$mode" in
  check | publish) ;;
  *) echo "usage: scripts/release.sh check|publish" >&2; exit 2 ;;
esac
scripts/sdk.sh check
if [ "$mode" = publish ]; then
  [ "$(git describe --exact-match --tags HEAD 2>/dev/null)" = "v$version" ] || { echo "HEAD is not tagged v$version" >&2; exit 1; }
  [ -z "$(git status --porcelain)" ] || { echo "the working tree is not clean" >&2; exit 1; }
fi
# Python: build sdist and wheel in a throwaway environment, check the metadata.
python3 -m venv "$out/venv"
"$out/venv/bin/pip" -q install build twine
"$out/venv/bin/python" -m build -q --outdir "$out/py" sdk/python
"$out/venv/bin/twine" check --strict "$out"/py/*
# TypeScript: the tarball npm would upload.
(cd sdk/typescript && npm pack --dry-run --json >/dev/null)
if [ "$mode" = check ]; then
  cargo publish --dry-run -p decuma-sdk --allow-dirty
  echo "release: decuma-sdk $version (crates.io, npm) and decuma $version (PyPI) package cleanly"
  exit 0
fi
cargo publish -p decuma-sdk
(cd sdk/typescript && npm publish --access public)
"$out/venv/bin/twine" upload "$out"/py/*
echo "release: published $version"
