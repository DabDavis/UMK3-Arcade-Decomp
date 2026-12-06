#!/usr/bin/env python3
"""--poke list that sets CMOS adjustments and keeps their checksum valid.

Usage: cmos_adj.py CMOS FRAME N=V [N=V ...]   (N, V hex)

CMOS is MAME's nvram file (build/mame/cmos.bin: the CMOS words, little-endian;
the byte is each word's low half). Adjustment N is a big-endian long at
1408000 + N*40h, one byte per 16-bit word (bytes at +0, +10h, +20h, +30h).
The checksum is NOT(sum of the B0h bytes from 1408000) & FFFFh, stored at
1408B00 (high byte) and 1408B10 (low). Prints the pokes for the bytes that
change, at FRAME, for umk3 run --poke (session 79).
"""
import sys

BASE = 0x1408000
NADJ = 0x2C


def main(argv):
    if len(argv) < 3:
        sys.exit(__doc__)
    data = open(argv[0], "rb").read()
    frame = int(argv[1])
    word0 = (BASE - 0x1400000) >> 4
    old = [data[2 * (word0 + i)] for i in range(0xB2)]
    new = list(old)
    for nv in argv[2:]:
        n, v = (int(x, 16) for x in nv.split("="))
        if not 0 <= n < NADJ:
            sys.exit(f"adjustment {n:X}h: only 0-{NADJ - 1:X}h")
        new[4 * n:4 * n + 4] = v.to_bytes(4, "big")
    s = ~sum(new[:0xB0]) & 0xFFFF
    new[0xB0:0xB2] = [s >> 8, s & 0xFF]
    pokes = [f"{BASE + 16 * i:X}={b:X}@{frame}" for i, (a, b) in enumerate(zip(old, new)) if a != b]
    print(",".join(pokes))


if __name__ == "__main__":
    main(sys.argv[1:])
