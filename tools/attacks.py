#!/usr/bin/env python3
"""Dump the attack descriptors: for each character, the attacks attack_check
can test, by attack id.

Usage: attacks.py PROG.bin > build/umk3_l12.attacks.txt

attack_lists (FFAF2480) holds a long per character id (0-19h) pointing at a
list of descriptor pointers indexed by attack id (attack_desc, FFAF23D0).
Characters that share a list are printed once. A list can have holes
(0 entries: Kano's 11h); the specials' attacks sit after them. A descriptor is 7 words:
  box: x, y, w, h (relative to the attacker; x mirrored when facing left)
  reactions: hit reaction << 8 | block reaction (hit_reactions / block_reactions)
  damage << 8 | the byte the blocked path compares (FFAFFEC0)
  one more word (1 almost everywhere)
Seen in a run: Reptile's attack 0Bh (26 damage, hit reaction 0Ah) on Kitana.
The normals (ids 0-0Eh, shared by every playable list; 0Fh is close_hp's) were named by doing
each one against an idle second player (--at attack_check, A0).
"""
import struct
import sys

ROM_BASE = 0xFF800000
ATTACK_LISTS = 0xFFAF2480
COMBO_DESCS = 0xFFAFE240
DESC_LO, DESC_HI = 0xFFAF2000, 0xFFB00000
CHARS = ("Kano Sonya Jax Nightwolf Sub-Zero Stryker Sindel Sektor Cyrax Kung-Lao Kabal "
         "Sheeva Shang-Tsung Liu-Kang Smoke Kitana Jade Mileena Scorpion Reptile Ermac "
         "Classic-Sub-Zero Human-Smoke Noob-Saibot Motaro Shao-Kahn").split()


NORMALS = ["high kick", "low kick", "high punch", "low punch", "sweep (B+LK)",
           "crouch LP", "crouch HK", "crouch LK", "uppercut (D+HP)", "jump-up punch",
           "jump-up kick", "jump kick (angled)", "jump punch (angled)", "roundhouse (B+HK)",
           "F+LK", "close HP (close_hp, a kombo's first hit)"]


def main():
    rom = open(sys.argv[1], "rb").read()

    def w(a):
        return struct.unpack_from("<H", rom, (a - ROM_BASE) // 8)[0]

    def l(a):
        return struct.unpack_from("<I", rom, (a - ROM_BASE) // 8)[0]

    bosses = {l(ATTACK_LISTS + 32 * 0x18), l(ATTACK_LISTS + 32 * 0x19)}   # Motaro, Shao Kahn
    by_list = {}
    for c, name in enumerate(CHARS):
        by_list.setdefault(l(ATTACK_LISTS + 32 * c), []).append(f"{c:02X} {name}")
    for base, users in by_list.items():
        print(f"== {', '.join(users)}  (list {base:08X})")
        print("   id desc      box x    y    w    h   hit blk  dmg  low  w6")
        n = 0                       # entries up to the last descriptor (0 = a hole)
        while l(base + 32 * n) == 0 or DESC_LO <= l(base + 32 * n) < DESC_HI:
            n += 1
        while n and l(base + 32 * (n - 1)) == 0:
            n -= 1
        for i in range(n):
            p = l(base + 32 * i)
            if p == 0:
                continue
            x, y, bw, bh, react, dmg, w6 = (w(p + 16 * k) for k in range(7))
            name = NORMALS[i] if i < len(NORMALS) and base not in bosses else ""
            print(f"   {i:2X} {p:08X}  {x:04X} {y:04X} {bw:04X} {bh:04X}  {react >> 8:2X}  {react & 255:2X}"
                  f"  {dmg >> 8:3d}  {dmg & 255:3d}  {w6:04X}  {name}")

    # The kombo strings (close_hp's steps) take their descriptors from a table of
    # their own, indexed by a byte of the step record (FF9F7870).
    print(f"== kombo strings  (combo_descs {COMBO_DESCS:08X}, by close_hp step)")
    print("   id desc      box x    y    w    h   hit blk  dmg  low  w6")
    i = 0
    while DESC_LO <= l(COMBO_DESCS + 32 * i) < DESC_HI:
        p = l(COMBO_DESCS + 32 * i)
        x, y, bw, bh, react, dmg, w6 = (w(p + 16 * k) for k in range(7))
        print(f"   {i:2X} {p:08X}  {x:04X} {y:04X} {bw:04X} {bh:04X}  {react >> 8:2X}  {react & 255:2X}"
              f"  {dmg >> 8:3d}  {dmg & 255:3d}  {w6:04X}")
        i += 1


if __name__ == "__main__":
    main()
