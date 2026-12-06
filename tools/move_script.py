#!/usr/bin/env python3
"""Input scripts for moves make specials does not do (air specials, held buttons,
two-player setups), built on make specials' per-fighter scripts.

Usage: move_script.py codes NAME BASE T0 "CODE;CODE;..."  [OUTDIR]
       move_script.py close NAME BASE WALK                 [OUTDIR]
       move_script.py repeat NAME BASE T0 EVERY N           [OUTDIR]
       move_script.py block NAME BASE [WALK]                [OUTDIR]
       (codes1p / close1p / repeat1p: the same with P2's coin and start dropped: a 1 player
       game against the CPU, the fight starting at 2417)

BASE is a make specials script name (build/specials/NN_KK: coin-up, picker, the
fight starting at 2552 with P1 = character NN facing right). Both modes keep the
base's lines before frame 2600 and write OUTDIR/NAME.txt and NAME.pokes (the
base's pokes; default OUTDIR build/moves2).

codes: from frame T0, each CODE is pressed for 2 frames then released for 2.
  A CODE is keys joined by "+": U D B F HP BL HK LP LK RN (P1; B = left) and
  2U 2D 2L 2R 2HP 2BL 2HK (P2, IN0 bits 8-14), 2LP 2LK 2RN (P2, IN1 bits 4-6). "wN" waits N frames, "hN:CODE"
  holds CODE N frames, a trailing "!" keeps it held into the next code
  (e.g. "h12:D!;D+HK" = a crouching HK).
repeat: the base's own move (its lines from 2620 on) N times, from T0, EVERY
  frames apart (repeat1p with make cpuvs: the CPU's answer to every special).
close: P1 walks forward WALK frames from 2600, then does the base's own move
  (its lines from 2620 on, shifted).
block: the base, but P2 holds BL from 2590 on (IN0 bit 13 kept down in
  every later line): each special against a blocking opponent (make
  specials_blocked, session 81). With WALK (> 0), P1 first walks forward
  WALK frames from 2600 and the move is shifted as in close.

tools/inputs/moves holds the scripts kept (make pcs runs them); see HANDOFF
session 78 for what each showed.
"""
import os
import sys

IN0 = {"U": 0, "D": 1, "B": 2, "F": 3, "HP": 4, "BL": 5, "HK": 6,
       "2U": 8, "2D": 9, "2L": 10, "2R": 11, "2HP": 12, "2BL": 13, "2HK": 14}
IN1 = {"LP": 0, "LK": 1, "RN": 2, "2LP": 4, "2LK": 5, "2RN": 6}
RELEASED = "FFFF FFFF FFFF"


def word(keys):
    a = b = 0
    for k in keys:
        if k in IN0:
            a |= 1 << IN0[k]
        else:
            b |= 1 << IN1[k]
    return f"{0xFFFF & ~a:04X} {0xFFFF & ~b:04X} FFFF"


P2_JOIN = {"950", "956", "970", "976", "1200", "1206"}   # P2's coins and start


def base_lines(base, one_player=False):
    pre, post = [], []
    for line in open(f"build/specials/{base}.txt"):
        if one_player and line.split()[:1] and line.split()[0] in P2_JOIN:
            continue
        if line.startswith("#") or not line.strip():
            pre.append(line)
            continue
        (pre if int(line.split()[0]) < 2600 else post).append(line)
    return pre, post


def codes(t, spec):
    out = []
    for c in spec.split(";"):
        if c.startswith("w"):
            t += int(c[1:])
            continue
        hold = 2
        if c.startswith("h"):
            n, c = c[1:].split(":")
            hold = int(n)
        keep = c.endswith("!")
        c = c.rstrip("!")
        out.append(f"{t} {word(c.split('+'))}\n")
        t += hold
        if not keep:
            out.append(f"{t} {RELEASED}\n")
            t += 2
    return out


def main():
    mode, name, base = sys.argv[1:4]
    one_player = mode.endswith("1p")
    mode = mode.removesuffix("1p")
    pre, post = base_lines(base, one_player)
    if mode == "codes":
        out = pre + codes(int(sys.argv[4]), sys.argv[5])
        outdir = sys.argv[6] if len(sys.argv) > 6 else "build/moves2"
    elif mode == "close":
        walk = int(sys.argv[4])
        shift = walk + 4 - 20
        out = pre + [f"2600 {word(['F'])}\n", f"{2600 + walk} {RELEASED}\n"]
        for line in post:
            p = line.split()
            out.append(f"{int(p[0]) + shift} {' '.join(p[1:])}\n")
        outdir = sys.argv[5] if len(sys.argv) > 5 else "build/moves2"
    elif mode == "repeat":
        t0, every, n = map(int, sys.argv[4:7])
        out = list(pre)
        for i in range(n):
            for line in post:
                p = line.split()
                out.append(f"{int(p[0]) - 2620 + t0 + i * every} {' '.join(p[1:])}\n")
        outdir = sys.argv[7] if len(sys.argv) > 7 else "build/moves2"
    elif mode == "block":
        bl = 1 << IN0["2BL"]
        args = sys.argv[4:]
        walk = int(args.pop(0)) if args and args[0].isdigit() else 0
        out = pre + [f"2590 {0xFFFF & ~bl:04X} FFFF FFFF\n"]
        shift = 0
        if walk:
            shift = walk + 4 - 20
            out += [f"2600 {0xFFFF & ~bl & ~(1 << IN0['F']):04X} FFFF FFFF\n",
                    f"{2600 + walk} {0xFFFF & ~bl:04X} FFFF FFFF\n"]
        for line in post:
            p = line.split()
            out.append(f"{int(p[0]) + shift} {int(p[1], 16) & ~bl:04X} {' '.join(p[2:])}\n")
        outdir = args[0] if args else "build/moves2"
    else:
        sys.exit(__doc__)
    os.makedirs(outdir, exist_ok=True)
    open(f"{outdir}/{name}.txt", "w").write("".join(out))
    open(f"{outdir}/{name}.pokes", "w").write(open(f"build/specials/{base}.pokes").read())


if __name__ == "__main__":
    main()
