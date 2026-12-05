#!/usr/bin/env python3
"""The VS-screen kombat kodes, read from the program ROM (nothing of the ROM is
kept in the repo).

    kodes.py PROG.bin            one line per kode: INDEX CODE HANDLER POKES

The six code digits (1062E10..1062E60, words 10h apart) are packed as hex
digits into one long and looked up in the long table FF8172C0 (0 ends it);
the index found goes to 1062AF0 and selects the handler from the
switch_inline table at FF9A38B0 (vs_kode_dispatch). POKES is a --poke list
that sets the six digits at frame 2400, while the VS screen of
tools/inputs/two_player_normals.txt is up (the kode is read at 2455).
"""
import struct
import sys

BASE = 0xFF800000
CODES = 0xFF8172C0
HANDLERS = 0xFF9A38B0
DIGITS = 0x1062E10
FRAME = 2400


def main():
    rom = open(sys.argv[1], "rb").read()

    def long(addr):
        o = (addr - BASE) // 8
        return struct.unpack("<I", rom[o:o + 4])[0]

    i = 0
    while long(CODES + 32 * i):
        code = "%06X" % long(CODES + 32 * i)
        pokes = ",".join("%X=%s@%d" % (DIGITS + 0x10 * k, code[k], FRAME) for k in range(6))
        print("%02X %s %08X %s" % (i, code, long(HANDLERS + 32 * i), pokes))
        i += 1


if __name__ == "__main__":
    main()
