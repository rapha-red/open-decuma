#!/usr/bin/env python3
"""Verify the signature of a Decuma webhook delivery without the product code.

Usage: verify_webhook.py <secret> <Decuma-Signatur header> <file with the raw body> [<now, unix seconds>]
Exit 0 when the signature matches and t lies within 5 minutes of now (default: this machine's
clock), 1 otherwise. The header is "t=<unix seconds>,v1=<hex HMAC-SHA256(secret, '<t>.<body>')>".
A receiver rejects an older delivery: that is the replay protection.
"""
import hashlib
import hmac
import sys
import time

TOLERANZ = 300


def main() -> int:
    secret, header, path = sys.argv[1:4]
    now = int(sys.argv[4]) if len(sys.argv) > 4 else int(time.time())
    parts = dict(p.split("=", 1) for p in header.split(","))
    body = open(path, "rb").read()
    expected = hmac.new(secret.encode(), parts["t"].encode() + b"." + body, hashlib.sha256).hexdigest()
    if abs(now - int(parts["t"])) > TOLERANZ:
        print("timestamp outside the 5-minute tolerance")
        return 1
    ok = hmac.compare_digest(expected, parts.get("v1", ""))
    print("signature ok" if ok else "signature mismatch")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
