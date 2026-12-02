"""Verify an exported Command-Log chain without the product code (format: https://decuma.de/en/docs/developers/architecture#command-log-format-version-1).

Input: JSON lines on stdin, one stored entry per line, in sequence order, with the fields
  mandant_id or account_id, seq, at, actor, command, payload, result, freigabeklasse,
  begruendung, prev_hash (hex), hash (hex), and origin and batch_id when the entry has them.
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
    # Hashed only when the caller set one, so entries without stay as they were.
    if row.get("origin") is not None:
        obj["origin"] = row["origin"]
    if row.get("batch_id") is not None:
        obj["batch_id"] = row["batch_id"]
    return hashlib.sha256(canonical(obj)).hexdigest()


def verify(lines, out=print, part=False) -> int:
    """Verifies JSON lines of entries; 0 when the chain is whole, 1 at the first fault.
    part: entries were left out (an export without payroll), so a gap is no fault; each entry is
    checked alone, and against its predecessor when that is there."""
    prev, expected_seq = "00" * 32, 1
    for line in lines:
        if not line.strip():
            continue
        row = json.loads(line)
        h = entry_hash(row)
        fault = None
        if row["seq"] < expected_seq or (row["seq"] != expected_seq and not part):
            fault = "gap"
        elif row["seq"] == expected_seq and row["prev_hash"] != prev:
            fault = "previous"
        elif row["hash"] != h:
            fault = "content"
        out(row["seq"], h, fault or "ok")
        if fault:
            return 1
        prev, expected_seq = row["hash"], row["seq"] + 1
    return 0


def main() -> int:
    return verify(sys.stdin)


if __name__ == "__main__":
    sys.exit(main())
