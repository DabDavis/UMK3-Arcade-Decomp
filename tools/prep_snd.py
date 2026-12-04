#!/usr/bin/env python3
"""Build the UMK3 sound ROM image (DCS board) from the arcade ROM set.

MAME (midwunit.cpp, ROM_REGION16_LE "dcs", ROMREGION_ERASEFF): four 1 MiB
EPROMs loaded with ROM_LOAD16_BYTE at 0x000000, 0x200000, 0x400000, 0x600000,
so 16-bit word w holds ROM byte w in its low half and FFh in its high half.
This image keeps only the low halves: byte w = word w & 0xff (4 MiB). The
first 4 KiB bank is the ADSP-2105 boot image (MAME dcs_boot).

Usage: prep_snd.py [path/to/umk3.zip] [out.bin]
"""
import hashlib
import sys
import zipfile

DEFAULT_ZIP = "/opt/fightcade/emulator/fbneo/ROMs/umk3.zip"
CHIP_SIZE = 0x100000
# (file, SHA1) in word order, as MAME lists them for umk3.
CHIPS = [
    ("l2.0_mortal_kombat_3_u2_ultimate.u2", "e3d2901f3bae1362742fc6ee0aa31c9f63b4dfa3"),
    ("l1_mortal_kombat_3_u3_music_spch.u3", "6165ebecfce7500e948d84492ffa19eed7f47091"),
    ("l1_mortal_kombat_3_u4_music_spch.u4", "e70ec83cd054de0da1e178720ed0035b8887f797"),
    ("l1_mortal_kombat_3_u5_music_spch.u5", "edf1d02a56dcf3349e6b4bb4097acfe7592305f4"),
]


def main():
    zpath = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_ZIP
    out = sys.argv[2] if len(sys.argv) > 2 else "build/umk3_snd.bin"
    image = bytearray()
    with zipfile.ZipFile(zpath) as z:
        for name, sha1 in CHIPS:
            data = z.read(name)
            if len(data) != CHIP_SIZE:
                sys.exit(f"{name}: size {len(data):#x}, want {CHIP_SIZE:#x}")
            if hashlib.sha1(data).hexdigest() != sha1:
                sys.exit(f"{name}: SHA1 mismatch (wrong ROM set?)")
            image += data
    with open(out, "wb") as f:
        f.write(image)
    print(f"wrote {out} ({len(image):#x} bytes)")


if __name__ == "__main__":
    main()
