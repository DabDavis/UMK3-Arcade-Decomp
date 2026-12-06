#!/usr/bin/env python3
# tools/dead_refs.py PCS...: never-run functions all of whose callers are inside unref_ functions
# (repeated to a fixpoint): candidates for the unref_ prefix. Run after make -B build/umk3_l12.flow.asm.
import re, sys, bisect
funcs = []
for l in open('build/umk3_l12.flow.funcs').readlines()[1:]:
    a, k, n, c = l.rstrip('\n').split('\t')[:4]
    funcs.append((int(a, 16), n))
funcs.sort(); starts = [a for a, _ in funcs]
def owner(x):
    i = bisect.bisect_right(starts, x) - 1
    return funcs[i][1] if i >= 0 else None
refs = {}
for l in open('build/umk3_l12.flow.asm'):
    m = re.match(r'^(\w+):\s+; refs: (.*)$', l)
    if m:
        rs = m.group(2)
        refs[m.group(1)] = None if '...' in rs else [int(r, 16) for r in rs.split(', ')]
pcs = set()
for f in sys.argv[1:]:
    pcs |= {int(x, 16) for x in open(f).read().split()}
dead = {n for _, n in funcs if n.startswith('unref_')}
changed = True
found = []
while changed:
    changed = False
    for a, n in funcs:
        if n in dead or a in pcs or n not in refs or refs[n] is None: continue
        if all(owner(r) in dead for r in refs[n]):
            dead.add(n); found.append((a, n)); changed = True
for a, n in found: print(f"{a:08X} {n}")
