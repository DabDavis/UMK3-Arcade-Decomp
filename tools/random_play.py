#!/usr/bin/env python3
"""Random-input 1 player games against the CPU, for coverage of the CPU's answers.

Usage: random_play.py BASE SEED FRAMES [OUTDIR] [--boss N] [--skill N] [--level N]

BASE is a make specials script name (build/specials/NN_KK: P1 = character NN);
its coin-up and picker lines are kept with P2's coin and start dropped
(move_script.py's codes1p), so the fight against the tower's first CPU
opponent starts at 2417. From 2420 to FRAMES, P1 gets a random stick
direction (or none) and 0-2 random buttons, held 2-12 frames, then released
1-6 frames (seeded by SEED: the same arguments give the same script). Every
20 frames P1's health (1060A60) is poked back to full (A6h), so the human
never loses: rounds end by time-out (or by the random moves) and the tower
goes on. --boss N makes the CPU opponent Motaro (18h), Shao Kahn (19h) or any fighter
00-17h: at 2100 the tower's opponent list (10622B0, set at 1815-1896) is pointed at a
word N in the ROM's tower lists (FFA879A0-FFA88960), so the first fight is N and the
next ones the words after it. 16h / 17h are in no list: p2_char (10615E0) = N at 2381
then (session 78's trick; it only takes when the fight starts after 2381). --skill N pokes
cpu_skill (1062270) = N every 300 frames (each match sets it again): a
skilled CPU answers more often (cpu_answer_pick's roll). --level N pokes
cpu_level (1062FB0, 0 Novice .. 3 Grand Master) every 300 frames from 2100:
the boss tables (motaro_far_table ...) pick by it (session 82). Writes
OUTDIR/rand_NN_KK_SEED.txt and .pokes (with _bossN / _skillN / _levelN added; default
outdir build/rand).
"""
import os
import random
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from move_script import base_lines, word  # noqa: E402

STICK = ["", "U", "D", "F", "B", "U+F", "U+B", "D+F", "D+B"]
BUTTONS = ["HP", "LP", "HK", "LK", "BL", "RN"]
HEALTH = 0x1060A60
START = 2420


def main():
    args = sys.argv[1:]
    opt = {}
    for o in ("--boss", "--skill", "--level"):
        if o in args:
            i = args.index(o)
            opt[o] = args[i + 1]
            del args[i:i + 2]
    boss, skill, level = opt.get("--boss"), opt.get("--skill"), opt.get("--level")
    base, seed, frames = args[0], int(args[1]), int(args[2])
    outdir = args[3] if len(args) > 3 else "build/rand"
    rng = random.Random(seed)
    pre, _ = base_lines(base, one_player=True)
    lines = [l for l in pre if not l.startswith("#") and l.strip()]
    t = START
    while t < frames:
        keys = [k for k in rng.choice(STICK).split("+") if k]
        keys += rng.sample(BUTTONS, rng.choice([0, 0, 1, 1, 1, 2]))
        hold = rng.randint(2, 12)
        lines.append(f"{t} {word(keys)}\n")
        lines.append(f"{t + hold} {word([])}\n")
        t += hold + rng.randint(1, 6)
    extra = ((f"_boss{boss}" if boss else "") + (f"_skill{skill}" if skill else "")
             + (f"_level{level}" if level else ""))
    name = f"rand_{base}_{seed}" + extra
    os.makedirs(outdir, exist_ok=True)
    with open(os.path.join(outdir, name + ".txt"), "w") as f:
        flags = "".join(f" {o} {v}" for o, v in opt.items())
        f.write(f"# random_play.py {base} {seed} {frames}{flags}: 1 player, random P1 inputs from {START},"
                " health kept full\n")
        f.writelines(lines)
    pokes = open(f"build/specials/{base}.pokes").read().strip()
    if boss:
        pokes += boss_pokes(int(boss, 16))
    if skill:
        pokes += "".join(f",1062270={skill}@{f}" for f in range(2450, frames, 300))
    if level:
        pokes += "".join(f",1062FB0={level}@{f}" for f in range(2100, frames, 300))
    pokes += "".join(f",{HEALTH:X}=A6@{f}" for f in range(START, frames, 20))
    with open(os.path.join(outdir, name + ".pokes"), "w") as f:
        f.write(pokes + "\n")


def boss_pokes(n):
    """Pokes making the tower's first CPU opponent fighter n (see the docstring)."""
    prog = open("build/umk3_l12_prog.bin", "rb").read()
    for a in range(0xFFA879A0, 0xFFA88960, 0x10):
        o = (a - 0xFF800000) // 8
        if prog[o] | prog[o + 1] << 8 == n:
            return f",10622B0={a & 0xFFFF:X}@2100,10622C0={a >> 16:X}@2100"
    return f",10615E0={n:X}@2381"


if __name__ == "__main__":
    main()
