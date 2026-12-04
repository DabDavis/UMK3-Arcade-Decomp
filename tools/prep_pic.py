#!/usr/bin/env python3
"""Extract the UMK3 security PIC program (U64, a PIC16C57) from the ROM set.

MAME (midwunit.cpp, umk3): ROM_REGION "serial_security:pic", 0x1009 bytes,
463_mk3_ultimate.u64: 2048 program words, 12 bits each, little-endian, then
the ID and configuration words. The image is the file as it is.

Usage: prep_pic.py [path/to/umk3.zip] [out.bin]
"""
import hashlib
import sys
import zipfile

DEFAULT_ZIP = "/opt/fightcade/emulator/fbneo/ROMs/umk3.zip"
NAME = "463_mk3_ultimate.u64"
SHA1 = "7f26045ed2c9ca94fadcb673ce10f28208aa720e"


def main():
    zpath = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_ZIP
    out = sys.argv[2] if len(sys.argv) > 2 else "build/umk3_pic.bin"
    with zipfile.ZipFile(zpath) as z:
        data = z.read(NAME)
    if hashlib.sha1(data).hexdigest() != SHA1:
        sys.exit(f"{NAME}: SHA1 mismatch (wrong ROM set?)")
    with open(out, "wb") as f:
        f.write(data)


if __name__ == "__main__":
    main()
