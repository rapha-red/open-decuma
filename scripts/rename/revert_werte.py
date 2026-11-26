"""Puts the German keys back inside `"werte": {...}` blocks (stored Angabe values) where the base had them."""
import json, os, re, subprocess, sys
base = sys.argv[1]
F = json.load(open('scripts/rename/map.json'))['fields']
R = {}
for k, v in F.items():
    R.setdefault(v, []).append(k)
files = subprocess.run(['git', 'diff', '--name-only', base, '--', '*.rs', '*.json', '*.ts', '*.svelte', '*.py'], capture_output=True, text=True).stdout.split()
n = 0
for f in files:
    if not os.path.exists(f) or 'openapi' in f or 'api.gen' in f or '/types' in f:
        continue
    b = subprocess.run(['git', 'show', f'{base}:{f}'], capture_output=True, text=True).stdout
    t = open(f).read()
    out, last = [], 0
    for m in re.finditer(r'"(?:werte?|angaben)":\s*\{|\("[a-z_]+", json!\(\{', t):
        if m.start() < last:
            continue
        depth, j = 0, m.end() - 1
        while j < len(t):
            depth += {'{': 1, '}': -1}.get(t[j], 0)
            if depth == 0:
                break
            j += 1
        block = t[m.start():j]
        def key(q):
            global n
            en = q.group(1)
            for de in R.get(en, []):
                if f'"{de}"' in b and f'"{en}"' not in b:
                    n += 1
                    return f'"{de}"' + q.group(2)
            return q.group(0)
        out.append(t[last:m.start()])
        out.append(re.sub(r'"([a-z_0-9]+)"(\s*:)', key, block))
        last = j
    out.append(t[last:])
    nt = ''.join(out)
    if nt != t:
        open(f, 'w').write(nt)
print('werte keys reverted:', n)
