"""Reverts JSON-key renames on lines that were rewritten: for chosen files all keys, elsewhere only the given
keys. Line pairs come from difflib between the base version and the working tree."""
import difflib, json, subprocess, sys, os
base, keys_all, files_all = sys.argv[1], sys.argv[2].split(','), set(sys.argv[3].split(',')) if len(sys.argv) > 3 else set()
F = json.load(open('scripts/rename/map.json'))['fields']
changed = subprocess.run(['git', 'diff', '--name-only', base, '--', '*.rs', '*.py', '*.json'], capture_output=True, text=True).stdout.split()
n = 0
for f in changed:
    if not os.path.exists(f) or f.startswith(('openapi/', 'sdk/python/decuma/types', 'sdk/rust/src/types')):
        continue
    b = subprocess.run(['git', 'show', f'{base}:{f}'], capture_output=True, text=True).stdout.split('\n')
    h = open(f).read().split('\n')
    pairs = [(de, F[de]) for de in (F if f in files_all else keys_all) if de in F]
    sm = difflib.SequenceMatcher(None, b, h, autojunk=False)
    for op, i1, i2, j1, j2 in sm.get_opcodes():
        if op != 'replace':
            continue
        for bi, hj in zip(range(i1, i2), range(j1, j2)):
            bl, hl = b[bi], h[hj]
            for de, en in pairs:
                for q in ('"', "'"):
                    d, e = q + de + q, q + en + q
                    if d in bl and e in hl:
                        hl = hl.replace(e, d, bl.count(d))
            if hl != h[hj]:
                h[hj] = hl
                n += 1
    open(f, 'w').write('\n'.join(h))
print('reverted lines:', n)
