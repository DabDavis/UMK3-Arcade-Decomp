#!/usr/bin/env python3
"""Per-move actions from make specials runs rerun with --watch on P1's action word.

The watch runs (one per build/specials/NN_MM, ~3 minutes on 8 cores):
  for m in build/specials/??_??.moves; do b=${m%.moves}; echo "target/release/umk3 run \
    build/umk3_l12_prog.bin 150800000 --recomp --gfx build/umk3_l12_gfx.bin --snd build/umk3_snd.bin \
    --pic build/umk3_pic.bin --cmos build/mame/cmos.bin --inputs $b.txt \
    --poke 10621E0=1@2500,10621F0=1@2500,1062200=1@2500 --watch 1073BA0 > build/tmp/act/$(basename $b).log 2>&1"; \
  done | xargs -P8 -I{} sh -c '{}'
(1073BA0 = P1's fighter process 10739B0 + 1F0h, the action word.)

Usage: python3 -I tools/move_actions.py build/specials build/tmp/act > build/tmp/move_actions.txt
Each line: run, stub, input (22 columns), then the actions set within 150 frames of the input
(stance 303h, crouch 301h/302h, 0 and block 700h left out; stops at the next stance).
"""
import glob
import os
import sys


def main():
    specials, logs = sys.argv[1], sys.argv[2]
    for m in sorted(glob.glob(os.path.join(specials, "??_??.moves"))):
        n = os.path.basename(m)[:-6]
        mv = open(m).read().split()
        f0, stub, desc = int(mv[0]), mv[1], " ".join(mv[2:])
        seq = []
        log = os.path.join(logs, n + ".log")
        if not os.path.exists(log):
            continue
        for line in open(log):
            if not line.startswith("watch"):
                continue
            p = line.split()
            new, fr = int(p[2].split("->")[1], 16), int(p[4])
            if f0 <= fr < f0 + 150:
                if new in (0x303, 0x302, 0x301, 0, 0x700):
                    if new == 0x303 and seq:
                        break
                    continue
                seq.append(f"{new:X}")
        print(n, stub, f"{desc:22s}", " ".join(seq))


if __name__ == "__main__":
    main()
