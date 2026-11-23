"""Verify an exported Command-Log chain without the product code (format: docs/command-log-format.md).

Input: JSON lines on stdin, one stored entry per line, in sequence order, with the fields
  mandant_id or account_id, seq, at, actor, command, payload, result, freigabeklasse,
  begruendung, prev_hash (hex), hash (hex).
Output: one line per entry, "<seq> <computed hash hex> ok|<fault>"; exit code 1 at the first fault.
"""
import hashlib
import json
import sys
from datetime import datetime, timezone


def canonical(value) -> bytes:
    """RFC 8785 for the values the format allows: objects, arrays, strings, integers, booleans, null.
    Keys are ASCII in practice, so sorting by code point equals sorting by UTF-16 code units."""
    def check(v):
        if isinstance(v, float):
            raise ValueError("floats are not part of the format; amounts are strings")
        if isinstance(v, dict):
            for x in v.values():
                check(x)
        if isinstance(v, list):
            for x in v:
                check(x)
    check(value)
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def entry_hash(row: dict) -> str:
    at = datetime.fromisoformat(row["at"]).astimezone(timezone.utc)
    scope = "mandant_id" if "mandant_id" in row else "account_id"
    obj = {
        "v": 1,
        scope: row[scope],
        "seq": row["seq"],
        "at": at.strftime("%Y-%m-%dT%H:%M:%S.%fZ"),
        "actor": row["actor"],
        "command": row["command"],
        "payload": row["payload"],
        "result": row["result"],
        "freigabeklasse": row["freigabeklasse"],
        "begruendung": row["begruendung"],
        "prev": row["prev_hash"],
    }
    return hashlib.sha256(canonical(obj)).hexdigest()


def main() -> int:
    prev, expected_seq = "00" * 32, 1
    for line in sys.stdin:
        if not line.strip():
            continue
        row = json.loads(line)
        h = entry_hash(row)
        fault = None
        if row["seq"] != expected_seq:
            fault = "gap"
        elif row["prev_hash"] != prev:
            fault = "previous"
        elif row["hash"] != h:
            fault = "content"
        print(row["seq"], h, fault or "ok")
        if fault:
            return 1
        prev, expected_seq = row["hash"], expected_seq + 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
