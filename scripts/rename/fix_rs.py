#!/usr/bin/env python3
"""Compiler-driven field renames in Rust callers of generated types (SDK examples and tests):
reads `cargo check --message-format=short` on stdin, replaces old field names at the reported place.
    cargo check ... 2>&1 | python3 scripts/rename/fix_rs.py"""
import json, os, re, sys
F = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'map.json')))['fields']
fixes = {}
for line in sys.stdin:
    m = re.match(r'([^:\s]+\.rs):(\d+):(\d+): error\[E0(?:609|560|026)\]: .*?field (?:named )?`([a-z_0-9]+)`', line)
    if m and m.group(4) in F:
        fixes.setdefault(m.group(1), []).append((int(m.group(2)), int(m.group(3)), m.group(4)))
n = 0
for f, fx in fixes.items():
    lines = open(f).read().split('\n')
    for ln, col, name in fx:
        s = lines[ln - 1]
        i = s.find(name, col - 1)
        if i < 0:
            i = s.find(name)
        if i >= 0:
            lines[ln - 1] = s[:i] + F[name] + s[i + len(name):]
            n += 1
    open(f, 'w').write('\n'.join(lines))
print(f'fix_rs: {n} fixed')
