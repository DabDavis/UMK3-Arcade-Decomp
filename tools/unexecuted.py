#!/usr/bin/env python3
"""Rank functions by listed instructions no run trace executed.

Usage: unexecuted.py [PCS...]   (default: build/pcs/*.pcs and the per-run
       traces make random / cpuvs / specials ... leave under build/)

Reads build/umk3_l12.flow.asm (instruction lines, not DW) and
build/umk3_l12.flow.funcs. Prints "LISTED EXECUTED", then one line per
function with unexecuted instructions, most first:
ADDR NAME UNEXECUTED LISTED FIRST_UNEXECUTED. Picks targets for new input
scripts (session 79); `tools/dead_refs.py` finds the never-run ones that only
dead code calls.
"""
import bisect
import collections
import glob
import re
import signal
import sys


def main(args):
    signal.signal(signal.SIGPIPE, signal.SIG_DFL)   # quiet under head
    files = args or glob.glob("build/pcs/*.pcs")
    pcs = set()
    for f in files:
        for line in open(f):
            line = line.strip()
            if line:
                pcs.add(int(line, 16))
    funcs = [line.rstrip("\n").split("\t") for line in open("build/umk3_l12.flow.funcs")][1:]
    starts = [int(f[0], 16) for f in funcs]
    total, unrun, first = collections.Counter(), collections.Counter(), {}
    listed = executed = 0
    for line in open("build/umk3_l12.flow.asm"):
        m = re.match(r"^([0-9A-F]{8}):   (?!DW )", line)
        if not m:
            continue
        a = int(m.group(1), 16)
        i = bisect.bisect_right(starts, a) - 1
        listed += 1
        total[i] += 1
        if a in pcs:
            executed += 1
        else:
            unrun[i] += 1
            first.setdefault(i, a)
    print(listed, executed)
    for i, c in sorted(unrun.items(), key=lambda x: -x[1]):
        print(funcs[i][0], funcs[i][2], c, total[i], f"{first[i]:X}")


if __name__ == "__main__":
    main(sys.argv[1:])
