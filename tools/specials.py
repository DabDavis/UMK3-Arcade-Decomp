#!/usr/bin/env python3
"""Input scripts that perform every selectable fighter's special moves.

Usage: specials.py MOVES.txt OUTDIR        write the scripts
       specials.py report OUTDIR           summarize OUTDIR/NN.log per move

For each of the 19 fighters the select screen reaches (the cursor skips the
hidden squares), writes OUTDIR/NN.txt (NN = character id) and OUTDIR/NN.moves.
The script coins up two players like tools/inputs/two_player_normals.txt
(P2 joins and stays idle: Scorpion), moves P1's cursor to the fighter and picks
it. Then, from frame START, every GAP frames P1 does one press-triggered move of
kind 0 or 1 (specials, projectiles) from the move lists (build/umk3_l12.moves.txt,
make moves), assuming P1 still faces right (B = left).
NN.moves lists "frame action/handler input" per move, for matching the log of
  umk3 run ... --inputs NN.txt --at attack_check,damage_player,<actions>
(make specials runs them). The report gives, per move, whether its action ran,
the attack ids attack_check was called with (A0) and the damage dealt
(damage_player, A10) within GAP frames of the input. Attack ids index the
character's own list (make attacks). A move that ran with damage but no attack id
hits some other way; one with neither missed, or is not an attack. Moves are done
one after another, so a teleport or a knockdown can leave the next one facing the
wrong way or out of range.
"""
import os
import re
import sys

START, GAP = 2620, 150
STEP = 2                     # frames a code is held, then released
# Select-screen cursor moves (right, then down) from Kitana's square, by character
# id, as tested (the cursor skips the hidden squares, so "down" is not a grid row).
GRID = {0x0F: (0, 0), 0x13: (1, 0), 0x01: (2, 0), 0x02: (3, 0), 0x03: (4, 0), 0x10: (5, 0),
        0x12: (6, 0), 0x00: (1, 1), 0x04: (5, 1), 0x07: (1, 2), 0x06: (2, 1), 0x05: (3, 1),
        0x08: (4, 1), 0x09: (5, 2), 0x0B: (2, 2), 0x0C: (3, 2), 0x0D: (4, 2), 0x0A: (1, 3),
        0x0E: (5, 3)}
# IN0 / IN1 bit of each code (active low).
IN0 = {"U": 0, "D": 1, "B": 2, "F": 3, "HP": 4, "BL": 5, "HK": 6}
IN1 = {"LP": 0, "LK": 1, "RN": 2}

HEADER = """900  FFFF FFFF FFFE
906  FFFF FFFF FFFF
930  FFFF FFFF FFFE
936  FFFF FFFF FFFF
950  FFFF FFFF FFFD
956  FFFF FFFF FFFF
970  FFFF FFFF FFFD
976  FFFF FFFF FFFF
1000 FFFF FFFF FFFB
1006 FFFF FFFF FFFF
1100 FFEF FFFF FFFF
1106 FFFF FFFF FFFF
1200 FFFF FFFF FFDF
1206 FFFF FFFF FFFF
"""


def ports(codes):
    a, b = 0xFFFF, 0xFFFF
    for c in codes:
        if c in IN0:
            a &= ~(1 << IN0[c])
        else:
            b &= ~(1 << IN1[c])
    return f"{a & 0xFFFF:04X} {b & 0xFFFF:04X} FFFF"


def parse(path):
    """{char id: [(addr, input tokens, trigger codes)]} for kind 0/1 press moves."""
    lists, chars, cur, cid = {}, {}, None, None
    for line in open(path):
        m = re.match(r"== (\w\w) ", line)
        if m:
            cid = int(m.group(1), 16)
            chars[cid] = []
            continue
        m = re.match(r"  (\w+) press\s+list (\w{8})(?: = .*)?$", line)
        if m:
            cur = m.group(2)
            if "=" in line:
                chars[cid] += lists.get(cur, [])
                cur = None
            else:
                lists[cur] = []
            continue
        m = re.match(r"  (\w+) (press|release)\s+handler (\w{8}): custom code, inline check win\s+\d+\s+(.*\+\S+)", line)
        if m and m.group(2) == "press":
            seq = m.group(4).split()
            chars[cid].append((m.group(3), seq[:-1], seq[-1].lstrip("+").split("+")))
            cur = None
            continue
        if re.match(r"  \w+ (press|release)", line):
            cur = None
            continue
        m = re.match(r"    \w{8} kind ([01]) win\s+\d+\s+(.*?)\s+act (\w{8})", line)
        if m and cur is not None:
            seq = m.group(2).split()
            if seq[-1].startswith("+"):
                mv = (m.group(3), seq[:-1], seq[-1].lstrip("+").split("+"))
                lists[cur].append(mv)
                chars[cid].append(mv)
    return chars


ATTACK_CHECK, DAMAGE_PLAYER = 0xFFAFF400, 0xFFB000B0
CHARS = ("Kano Sonya Jax Nightwolf Sub-Zero Stryker Sindel Sektor Cyrax Kung-Lao Kabal "
         "Sheeva Shang-Tsung Liu-Kang Smoke Kitana Jade Mileena Scorpion Reptile").split()


def report(out):
    for cid in sorted(GRID):
        mpath, lpath = (os.path.join(out, f"{cid:02X}.{e}") for e in ("moves", "log"))
        if not os.path.exists(lpath):
            continue
        events = []                            # (frame, pc, a0, a10)
        for line in open(lpath):
            w = line.split()
            if w and w[0] == "at":
                # at PC from PPC frame N a0 X a8 X a10 X a13 X
                events.append((int(w[5]), int(w[1], 16), int(w[7], 16), int(w[11], 16)))
        print(f"== {cid:02X} {CHARS[cid]}")
        for line in open(mpath):
            t0, addr, *inp = line.split()
            t0, addr = int(t0), int(addr, 16)
            ev = [e for e in events if t0 <= e[0] < t0 + GAP]
            ran = any(e[1] == addr for e in ev)
            ids = sorted({e[2] for e in ev if e[1] == ATTACK_CHECK})
            dmg = [e[3] for e in ev if e[1] == DAMAGE_PLAYER]
            if not ran:                         # the buttons did a normal instead
                print(f"  {' '.join(inp):22s} act {addr:08X} did not run")
                continue
            print(f"  {' '.join(inp):22s} act {addr:08X} ran"
                  f"  attack {','.join(f'{i:X}h' for i in ids) or '-':10s}"
                  f"  damage {','.join(str(d) for d in dmg) or '-'}")


def main():
    if sys.argv[1] == "report":
        return report(sys.argv[2])
    chars = parse(sys.argv[1])
    out = sys.argv[2]
    os.makedirs(out, exist_ok=True)
    for cid, (right, down) in GRID.items():
        lines, t = [HEADER.rstrip("\n")], 1260
        for code, n in (("F", right), ("D", down)):
            for _ in range(n):
                lines += [f"{t} {ports([code])}", f"{t + 4} {ports([])}"]
                t += 20
        lines += [f"{t + 20} {ports(['HP'])}", f"{t + 26} {ports([])}"]
        moves, t0 = [], START
        seen = set()
        for addr, seq, trig in chars.get(cid, []):
            key = (addr, tuple(seq), tuple(trig))
            if key in seen:
                continue
            seen.add(key)
            t = t0
            for c in seq:
                lines += [f"{t} {ports([c])}", f"{t + STEP} {ports([])}"]
                t += 2 * STEP
            lines += [f"{t} {ports(trig)}", f"{t + 6} {ports([])}"]
            moves.append(f"{t0} {addr} {' '.join(seq)} +{'+'.join(trig)}")
            t0 += GAP
        with open(os.path.join(out, f"{cid:02X}.txt"), "w") as f:
            f.write(f"# specials.py: character {cid:02X}, {len(moves)} moves from frame {START}\n")
            f.write("\n".join(lines) + "\n")
        with open(os.path.join(out, f"{cid:02X}.moves"), "w") as f:
            f.write("\n".join(moves) + "\n")


if __name__ == "__main__":
    main()
