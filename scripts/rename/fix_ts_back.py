#!/usr/bin/env python3
"""Second direction of fix_ts.py: where the app uses an English name the API kept German (rule data, kept
structs), put the German name back when the type in the error message has it."""
import json, os, re, subprocess, sys
APP = os.path.abspath(sys.argv[1])
F = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'map.json')))['fields']
R = {}
for k, v in F.items():
    R.setdefault(v, []).append(k)
for k, v in {'eintrag': 'entry', 'eintraege': 'entries', 'schluessel': 'key', 'quelle': 'source', 'quelle_url': 'source_url', 'von': 'from_date', 'bis': 'to_date'}.items():
    R.setdefault(v, []).append(k)
for rnd in range(6):
    out = subprocess.run(['npx', 'svelte-check', '--tsconfig', './tsconfig.json', '--output', 'machine'], cwd=APP, capture_output=True, text=True).stdout
    fixes = {}
    for line in out.splitlines():
        m = re.match(r'\d+ ERROR "([^"]+)" (\d+):(\d+) "(.*)"$', line)
        if not m:
            continue
        p = re.search(r"Property '([a-z_0-9]+)' does not exist|'([a-z_0-9]+)' does not exist in type|property '([a-z_0-9]+)'", m.group(4))
        name = p and next(g for g in p.groups() if g)
        if name in R:
            de = [d for d in R[name] if re.search(r'\b' + d + r'\??:', m.group(4))]
            if not de and len(R[name]) == 1:
                de = R[name]
            if de:
                fixes.setdefault(m.group(1), []).append((int(m.group(2)), int(m.group(3)), name, de[0]))
    n = 0
    for f, fx in fixes.items():
        path = os.path.join(APP, f)
        lines = open(path).read().split('\n')
        for ln, col, name, de in fx:
            s = lines[ln - 1]
            i = s.find(name, max(col - 1 - len(name), 0))
            if i < 0:
                i = s.find(name)
            if i >= 0:
                lines[ln - 1] = s[:i] + de + s[i + len(name):]
                n += 1
        open(path, 'w').write('\n'.join(lines))
    print(f'back round {rnd}: {n} fixed')
    if n == 0:
        break
