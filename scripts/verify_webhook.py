#!/usr/bin/env python3
"""Verify the signature of a Decuma webhook delivery without the product code.

Usage: verify_webhook.py <secret> <Decuma-Signatur header> <file with the raw body>
Exit 0 when the signature matches, 1 otherwise. The header is
"t=<unix seconds>,v1=<hex HMAC-SHA256(secret, '<t>.<body>')>".
"""
import hashlib
import hmac
import sys


def main() -> int:
    secret, header, path = sys.argv[1:4]
    parts = dict(p.split("=", 1) for p in header.split(","))
    body = open(path, "rb").read()
    expected = hmac.new(secret.encode(), parts["t"].encode() + b"." + body, hashlib.sha256).hexdigest()
    ok = hmac.compare_digest(expected, parts.get("v1", ""))
    print("signature ok" if ok else "signature mismatch")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
