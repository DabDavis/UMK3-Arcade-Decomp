#!/usr/bin/env python3
"""Build the UMK3 (rev L1.2) TMS34010 program image from the arcade ROM set.

The board stores the 16-bit program across two 8-bit EPROMs:
u54 holds the even (low) bytes and u63 the odd (high) bytes
(MAME midwunit.cpp: ROM_LOAD16_BYTE at 0 and 1). The image maps at
bit address 0xFF800000-0xFFFFFFFF, so byte offset = (bitaddr - 0xFF800000) / 8.

Usage: prep_rom.py [path/to/umk3.zip] [out.bin]
"""
import hashlib
import struct
import sys
import zipfile

DEFAULT_ZIP = "/opt/fightcade/emulator/fbneo/ROMs/umk3.zip"
EVEN = ("l1.2_mortal_kombat_3_u54_ultimate.u54", "7015a55f3d745c6aeb8630903e2d5cd9554b2766")
ODD = ("l1.2_mortal_kombat_3_u63_ultimate.u63", "18a8e29cc3e8ce5cc0e10f8386d43e7f44fd7b75")
ROM_BASE = 0xFF800000  # bit address of byte 0


def load(z, name, sha1):
    data = z.read(name)
    got = hashlib.sha1(data).hexdigest()
    if got != sha1:
        sys.exit(f"{name}: SHA1 {got} does not match MAME's {sha1} (different revision?)")
    return data


def main():
    zpath = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_ZIP
    out = sys.argv[2] if len(sys.argv) > 2 else "build/umk3_l12_prog.bin"
    with zipfile.ZipFile(zpath) as z:
        even = load(z, *EVEN)
        odd = load(z, *ODD)
    image = bytearray(len(even) * 2)
    image[0::2] = even
    image[1::2] = odd
    with open(out, "wb") as f:
        f.write(image)

    # TMS34010 vectors sit at the top of the address space (0xFFFFFC00-0xFFFFFFFF),
    # 32 bits each, little-endian; the reset vector is the last one.
    def vec(n):
        off = len(image) - 4 * (n + 1)
        return struct.unpack_from("<I", image, off)[0]

    reset = vec(0)
    print(f"wrote {out} ({len(image)} bytes), sha1 {hashlib.sha1(image).hexdigest()}")
    print(f"reset vector: {reset:08X}h", "(in ROM, word-aligned)" if reset >= ROM_BASE and reset % 16 == 0 else "(UNEXPECTED)")
    for n in range(1, 16):
        print(f"  vector {n:2d}: {vec(n):08X}h")


if __name__ == "__main__":
    main()
