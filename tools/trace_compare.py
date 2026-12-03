#!/usr/bin/env python3
"""Compare addresses MAME actually executed against flow.py's static analysis.

Usage: trace_compare.py FLOW_PREFIX TABLE.tsv PCS_FILE... [--entries OUT.txt]

Reports:
  - executed PCs flow.py already has as instruction starts (confirmed code)
  - executed PCs that fall INSIDE one of flow.py's instructions (analysis bug)
  - executed PCs flow.py treats as data (missed code), grouped into runs
  - how many entry points of each kind (vec/sub/tbl/ptr/dptr) were executed
--entries writes the first address of every missed run, for
`flow.py --entries` to use as extra, trusted entry points.
"""
import re
import sys
from collections import defaultdict

ROM_BASE = 0xFF800000

args = sys.argv[1:]
entries_out = None
if "--entries" in args:
    i = args.index("--entries")
    entries_out = args[i + 1]
    del args[i:i + 2]
prefix, table_path, pcs_files = args[0], args[1], args[2:]

lengths = {}
for line in open(table_path):
    a, ln, _ = line.split("\t", 2)
    lengths[int(a, 16)] = int(ln)

starts = set()
owner = {}
labels = {}
insn_re = re.compile(r"^([0-9A-F]{8}):   (?!DW )")
label_re = re.compile(r"^(\w+):")
for line in open(prefix + ".asm"):
    m = insn_re.match(line)
    if m:
        a = int(m.group(1), 16)
        starts.add(a)
        for w in range(a, a + lengths[a], 16):
            owner[w] = a
for line in open(prefix + ".funcs"):
    f = line.rstrip("\n").split("\t")
    if f[0] != "addr":
        labels[int(f[0], 16)] = f[1]

executed = set()
for p in pcs_files:
    executed.update(int(l, 16) for l in open(p) if l.strip())

rom = sorted(a for a in executed if a >= ROM_BASE)
outside = sorted(a for a in executed if a < ROM_BASE)
confirmed = [a for a in rom if a in starts]
inside = [a for a in rom if a not in starts and a in owner]
missed = [a for a in rom if a not in owner]

# Group missed PCs into runs (gap of at most 6 words = one long instruction).
runs = []
for a in missed:
    if runs and a - runs[-1][-1] <= 6 * 16:
        runs[-1].append(a)
    else:
        runs.append([a])

print(f"executed PCs:            {len(executed)}  ({len(outside)} outside program ROM)")
print(f"  confirmed code:        {len(confirmed)}  ({100 * len(confirmed) / max(1, len(rom)):.1f}% of executed ROM PCs)")
print(f"  inside an instruction: {len(inside)}  (flow.py decoded these bytes wrongly)")
print(f"  missed (seen as data): {len(missed)} in {len(runs)} runs")
print(f"static code executed:    {len(confirmed)}/{len(starts)} instructions = {100 * len(confirmed) / len(starts):.1f}% (low is normal: one recording only reaches part of the game)")

by_kind = defaultdict(lambda: [0, 0])
for a, k in labels.items():
    by_kind[k][0] += 1
    if a in executed:
        by_kind[k][1] += 1
print("entry points executed:   " + ", ".join(f"{k} {e}/{n}" for k, (n, e) in sorted(by_kind.items())))

if inside:
    print("\nexecuted mid-instruction (first 15):")
    for a in inside[:15]:
        print(f"  {a:08X} inside insn at {owner[a]:08X}")
if runs:
    print("\nlargest missed runs (first PC, executed PCs in run):")
    for r in sorted(runs, key=len, reverse=True)[:15]:
        print(f"  {r[0]:08X}  {len(r)}")
if outside:
    print("\nexecuted outside ROM (first 10): " + " ".join(f"{a:08X}" for a in outside[:10]))

if entries_out:
    with open(entries_out, "w") as f:
        f.write("# Missed code found by MAME tracing (tools/trace_compare.py)\n")
        for r in runs:
            f.write(f"{r[0]:08X}\n")
    print(f"\nwrote {len(runs)} entry points to {entries_out}")
