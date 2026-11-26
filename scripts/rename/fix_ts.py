#!/usr/bin/env python3
"""Compiler-driven rename in the app: runs svelte-check (machine output), and where an error names a
property of the old field map that no longer exists, replaces that identifier at the reported place.
Repeat until nothing changes.   python3 scripts/rename/fix_ts.py <app dir>"""
import json
import os
import re
import subprocess
import sys

APP = os.path.abspath(sys.argv[1])
F = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'map.json')))['fields']
RE = re.compile(r"'([a-z_][a-z0-9_]*)' does not exist|Property '([a-z_][a-z0-9_]*)' does not exist|property '([a-z_][a-z0-9_]*)'")
for rnd in range(8):
    out = subprocess.run(['npx', 'svelte-check', '--tsconfig', './tsconfig.json', '--output', 'machine'], cwd=APP,
                         capture_output=True, text=True).stdout
    fixes = {}
    errors = 0
    for line in out.splitlines():
        m = re.match(r'\d+ ERROR "([^"]+)" (\d+):(\d+) "(.*)"$', line)
        if not m:
            continue
        errors += 1
        f, ln, col, msg = m.group(1), int(m.group(2)), int(m.group(3)), m.group(4)
        p = RE.search(msg)
        name = p and next(g for g in p.groups() if g)
        if name in F:
            fixes.setdefault(f, []).append((ln, col, name))
    n = 0
    for f, fx in fixes.items():
        path = os.path.join(APP, f)
        lines = open(path).read().split('\n')
        for ln, col, name in fx:
            s = lines[ln - 1]
            i = s.find(name, max(col - 1 - len(name), 0))
            if i < 0:
                i = s.find(name)
            if i >= 0 and not re.match(r'[A-Za-z0-9_]', s[i + len(name):i + len(name) + 1] or ' '):
                lines[ln - 1] = s[:i] + F[name] + s[i + len(name):]
                n += 1
        open(path, 'w').write('\n'.join(lines))
    print(f'round {rnd}: {errors} errors, {n} fixed')
    if n == 0:
        break
