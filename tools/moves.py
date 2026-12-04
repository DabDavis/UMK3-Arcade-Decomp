#!/usr/bin/env python3
"""Dump the special-move lists: for each character and button, the moves its
press/release handler checks, with their input sequences.

Usage: moves.py PROG.bin > build/umk3_l12.moves.txt

Tables (see symbols.txt): button_press_moves / button_release_moves hold a
long per button (0 HP 1 LP 2 BL 3 HK 4 LK 5 RN) pointing at a long per
character id (0-17h), each a handler `MOVI movelist,A14; JR special_move_scan`.
A move list entry is 160h bits; the list ends with a 0 long:
  +00h, +20h  longs (masks?)          +40h  kind (word, move_kind_table)
  +50h  pre-check routine or 0         +70h  action routine
  +90h  frame window                   +A0h  sequence when facing right
  +100h sequence when facing left (6 words each, 0-terminated, newest first)
Sequence codes: 0-5 buttons as above, 6 up, 7 down, 8 left, 9 right.
Printed oldest first, with left/right as B/F for the facing-right copy.
"""
import struct
import sys

ROM_BASE = 0xFF800000
PRESS, RELEASE = 0xFF9CD620, 0xFF9D2210
CHARS = ("Kano Sonya Jax Nightwolf Sub-Zero Stryker Sindel Sektor Cyrax Kung-Lao Kabal "
         "Sheeva Shang-Tsung Liu-Kang Smoke Kitana Jade Mileena Scorpion Reptile Ermac "
         "Classic-Sub-Zero Human-Smoke Noob-Saibot").split()
BUTTONS = "HP LP BL HK LK RN".split()
CODES = {0: "HP", 1: "LP", 2: "BL", 3: "HK", 4: "LK", 5: "RN", 6: "U", 7: "D", 8: "B", 9: "F"}


def main():
    rom = open(sys.argv[1], "rb").read()

    def w(a):
        return struct.unpack_from("<H", rom, (a - ROM_BASE) // 8)[0]

    def l(a):
        return struct.unpack_from("<I", rom, (a - ROM_BASE) // 8)[0]

    def seq(a):
        out = []
        for i in range(6):
            c = w(a + 16 * i)
            if c == 0:
                break
            out.append(CODES.get(c, f"?{c:X}"))
        return " ".join(reversed(out))

    def movi_target(handler):
        # MOVI IL,A14: opcode 09EEh, then the 32-bit immediate.
        if w(handler) != 0x09EE:
            return None
        return w(handler + 16) | w(handler + 32) << 16

    seen = {}
    for c, name in enumerate(CHARS):
        print(f"== {c:02X} {name}")
        for table, kind in ((PRESS, "press"), (RELEASE, "release")):
            for b, bname in enumerate(BUTTONS):
                h = l(l(table + 32 * b) + 32 * c)
                if not h:
                    continue
                lst = movi_target(h)
                if lst is None:
                    print(f"  {bname} {kind:7s} handler {h:08X} (not a move list)")
                    continue
                if lst in seen:
                    print(f"  {bname} {kind:7s} list {lst:08X} = {seen[lst]}")
                    continue
                seen[lst] = f"{name} {bname} {kind}"
                print(f"  {bname} {kind:7s} list {lst:08X}")
                a = lst
                while l(a):
                    pre = l(a + 0x50)
                    print(f"    {a:08X} kind {w(a + 0x40):X} win {w(a + 0x90):3d}  "
                          f"{seq(a + 0xA0) + ' ' + ('+' if kind == 'press' else '^') + bname:28s}"
                          f" act {l(a + 0x70):08X}" + (f" pre {pre:08X}" if pre else "")
                          + f"  [{l(a):08X} {l(a + 0x20):08X}]")
                    if seq(a + 0x100).translate(str.maketrans("BF", "FB")) != seq(a + 0xA0):
                        print(f"      (facing left: {seq(a + 0x100)})")
                    a += 0x160


if __name__ == "__main__":
    main()
