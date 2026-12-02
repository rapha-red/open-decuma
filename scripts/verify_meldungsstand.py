"""Recompute the hash of a Meldungsstand without the product code (format: https://decuma.de/en/docs/developers/architecture#meldungsstand-format-version-1).

Input: the Meldungsstand object as JSON on stdin. Output: its SHA-256 in hex.
With --hash <hex>: exit code 1 when the computed hash differs.
"""
import hashlib
import json
import sys


def canonical(value) -> bytes:
    """RFC 8785 for the values the format allows: objects, arrays, strings, integers, null."""
    def check(v):
        if isinstance(v, float):
            raise ValueError("floats are not part of the format; amounts are strings")
        for x in (v.values() if isinstance(v, dict) else v if isinstance(v, list) else []):
            check(x)
    check(value)
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def main() -> int:
    stand = json.load(sys.stdin)
    if stand.get("v") != 1:
        print("unknown format version", stand.get("v"), file=sys.stderr)
        return 1
    h = hashlib.sha256(canonical(stand)).hexdigest()
    print(h)
    if "--hash" in sys.argv:
        return 0 if sys.argv[sys.argv.index("--hash") + 1].lower() == h else 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
