#!/usr/bin/env python3
"""List a ROM table of code pointers and whether any run trace executed each.

Usage: table_runs.py TABLE COUNT [PCS...]   (TABLE hex bit address, COUNT hex)
       table_runs.py --switches [PCS...]

Reads the longs at TABLE, TABLE + 20h, ... (COUNT of them) from
build/umk3_l12_prog.bin and prints "INDEX TARGET NAME run|NOT RUN", NAME from
build/umk3_l12.flow.funcs. PCS defaults to every *.pcs under build/ outside
build/tmp. Finds switch cases, reaction entries and handlers no run has
reached (session 81: block_reactions 2 = the blocked uppercut; reaction_table
entries).

--switches: every executed CALLA switch_inline whose count is a MOVK / MOVI
to A1 just before it; prints the cases (ROM pointers to named code other
than process_idle / process_die) no run executed: "SITE case N -> TARGET
NAME" (session 81: tournament_second_wins, team_round_draw ...).
"""
import re
import subprocess
import sys

ROM_BASE = 0xFF800000


def switches(pcs, names, rd):
    lines = open("build/umk3_l12.flow.asm").read().split("\n")
    for i, line in enumerate(lines):
        m = re.match(r"([0-9A-F]{8}):\s+CALLA\s+switch_inline", line)
        if not m or int(m.group(1), 16) not in pcs:
            continue
        site = int(m.group(1), 16)
        count = None
        for k in range(i - 1, i - 4, -1):
            mm = re.search(r"(MOVK|MOVI)\s+([0-9A-F]+)h?,A1$", lines[k])
            if mm:
                count = int(mm.group(2), 16)
                break
        for j in range(count or 0):
            t = rd(site + 0x30 + j * 0x20)
            if t in names and t not in pcs and \
                    names[t] not in ("process_idle", "process_die"):
                print("%08X case %X -> %08X %s" % (site, j, t, names[t]))


def main(args):
    sw = args[:1] == ["--switches"]
    if sw:
        args = args[1:]
    elif len(args) < 2:
        sys.exit(__doc__)
    files = (args if sw else args[2:]) or subprocess.run(
        ["find", "build", "-name", "*.pcs", "-not", "-path", "*/tmp/*"],
        capture_output=True, text=True).stdout.split()
    pcs = set()
    for f in files:
        with open(f) as fh:
            pcs.update(int(line, 16) for line in fh if line.strip())
    names = {}
    with open("build/umk3_l12.flow.funcs") as fh:
        for line in fh:
            parts = line.rstrip("\n").split("\t")
            try:
                names[int(parts[0], 16)] = parts[2]
            except (ValueError, IndexError):
                pass
    rom = open("build/umk3_l12_prog.bin", "rb").read()

    def rd(a):
        o = (a - ROM_BASE) // 8
        return int.from_bytes(rom[o:o + 4], "little")
    if sw:
        return switches(pcs, names, rd)
    table, count = int(args[0], 16), int(args[1], 16)
    for i in range(count):
        v = rd(table + i * 0x20)
        print("%2X %08X %-30s %s" % (i, v, names.get(v, "?"),
                                     "run" if v in pcs else "NOT RUN"))


if __name__ == "__main__":
    main(sys.argv[1:])
