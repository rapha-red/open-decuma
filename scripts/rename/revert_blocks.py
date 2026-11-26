"""Puts back the German keys of protected blocks (`werte`, `wert`, `bezug`, value tuples) by aligning
each block with the same block of the base version: the k-th block of a file in order."""
import json, os, re, subprocess, sys
base = sys.argv[1]
F = json.load(open('scripts/rename/map.json'))['fields']
RX = re.compile(r'"(?:werte?|bezug|felder)":\s*\{|\("[a-z_]+", json!\(\{')
def blocks(t):
    out = []
    for m in RX.finditer(t):
        depth, j = 0, t.index('{', m.start())
        k = j
        while k < len(t):
            depth += {'{': 1, '}': -1}.get(t[k], 0)
            if depth == 0:
                break
            k += 1
        out.append((j, k))
    return out
files = subprocess.run(['git', 'diff', '--name-only', base, '--', '*.rs', '*.json', '*.py'], capture_output=True, text=True).stdout.split()
n = 0
for f in files:
    if not os.path.exists(f) or 'openapi' in f or '/types' in f or f.startswith('scripts/rename'):
        continue
    b = subprocess.run(['git', 'show', f'{base}:{f}'], capture_output=True, text=True).stdout
    h = open(f).read()
    bb, hb = blocks(b), blocks(h)
    if len(bb) != len(hb):
        print('skip (block count differs):', f, len(bb), len(hb))
        continue
    parts, last = [], 0
    for (b0, b1), (h0, h1) in zip(bb, hb):
        bk = re.findall(r'"([a-z_0-9]+)"(\s*:)', b[b0:b1])
        hblock = h[h0:h1]
        hk = re.findall(r'"([a-z_0-9]+)"(\s*:)', hblock)
        if len(bk) == len(hk):
            it = iter(bk)
            def put(q):
                global n
                de = next(it)[0]
                if q.group(1) != de and F.get(de) == q.group(1):
                    n += 1
                    return f'"{de}"' + q.group(2)
                return q.group(0)
            hblock = re.sub(r'"([a-z_0-9]+)"(\s*:)', put, hblock)
        parts.append(h[last:h0])
        parts.append(hblock)
        last = h1
    parts.append(h[last:])
    nt = ''.join(parts)
    if nt != h:
        open(f, 'w').write(nt)
print('block keys reverted:', n)
