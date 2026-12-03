#!/usr/bin/env python3
"""Build the UMK3 (rev L1.2) graphics ROM image from the arcade ROM set.

MAME (midwunit.cpp, ROM_REGION "video"): a 32 MiB region filled by 1 MiB
EPROMs, four to a bank, byte-interleaved (ROM_LOAD32_BYTE: chip k of a bank
holds bytes k, k+4, k+8, ...). Bank 0x1000000 is not populated on UMK3 and
reads as zero, like the unused tail of the region.

The CPU sees this at bit address 0x02000000 + 16*w for word w of the current
bank (video control bits 8-9 select 0x800000-byte steps); see wolfunit.rs.

Usage: prep_gfx.py [path/to/umk3.zip] [out.bin]
"""
import hashlib
import sys
import zipfile

DEFAULT_ZIP = "/opt/fightcade/emulator/fbneo/ROMs/umk3.zip"
REGION_SIZE = 0x2000000
CHIP_SIZE = 0x100000
# (file, offset in region, SHA1) as MAME lists them for umk3.
CHIPS = [
    ("l1_mortal_kombat_3_u133_game_rom.u133", 0x0000000, "31bba640c351fdccc6685cadb74dd79a3f910ce8"),
    ("l1_mortal_kombat_3_u132_game_rom.u132", 0x0000001, "405b05f5a5a55667c2be17d4b399129bdacefd90"),
    ("l1_mortal_kombat_3_u131_game_rom.u131", 0x0000002, "2cec91116771951c0380cec5debf4cbb40c14c61"),
    ("l1_mortal_kombat_3_u130_game_rom.u130", 0x0000003, "e6dfab4e23d9cc38ae56c1bbf10ccd160e8fad5e"),
    ("l1_mortal_kombat_3_u129_game_rom.u129", 0x0400000, "9697e35e8bb51d6d36b1d7ae47377b446e57682f"),
    ("l1_mortal_kombat_3_u128_game_rom.u128", 0x0400001, "ac5c1c6f744186540f4ab100d9bd4ce6007e600b"),
    ("l1_mortal_kombat_3_u127_game_rom.u127", 0x0400002, "f5183abea2e5eb2c2c8cefa72c9ed321679f5128"),
    ("l1_mortal_kombat_3_u126_game_rom.u126", 0x0400003, "94ea7b2eed7dae66f5dd676c20d6b360140e3e0e"),
    ("l1_mortal_kombat_3_u125_game_rom.u125", 0x0800000, "0474a14fa8dbfea0b0889c1d1756b86391683558"),
    ("l1_mortal_kombat_3_u124_game_rom.u124", 0x0800001, "45d68af1a56994376e086d840502453c8d6be700"),
    ("l1_mortal_kombat_3_u123_game_rom.u123", 0x0800002, "cdc9dc12e162255845c6627b1e35182b7e8502d0"),
    ("l1_mortal_kombat_3_u122_game_rom.u122", 0x0800003, "a5f8db559293978f23e6f105543d8b2e170a2e0d"),
    ("umk-u121.bin", 0x0c00000, "3d53180eec649e9616c4b87db55573f12d9bfee3"),
    ("umk-u120.bin", 0x0c00001, "77cdc1eaf630ccb7233f5532f8b08191d00f0816"),
    ("umk-u119.bin", 0x0c00002, "24dc83b7aa531ebd399258ffa7b2e028f1c4a28e"),
    ("umk-u118.bin", 0x0c00003, "227cab34798c440b2a45223567113df5f17d913f"),
    ("umk-u113.bin", 0x1400000, "ed3068afa98287ea290d1f537f5009d3b6d683da"),
    ("umk-u112.bin", 0x1400001, "dbf22e55d200eb9ff550f48b223cf0c6114a9357"),
    ("umk-u111.bin", 0x1400002, "e70b7599fef82001f762fc2c48f7b85474431ccc"),
    ("umk-u110.bin", 0x1400003, "059c1c71a2d92ee6db36c09831d213a48a7e81d0"),
]


def main():
    zpath = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_ZIP
    out = sys.argv[2] if len(sys.argv) > 2 else "build/umk3_l12_gfx.bin"
    image = bytearray(REGION_SIZE)
    with zipfile.ZipFile(zpath) as z:
        for name, offset, sha1 in CHIPS:
            data = z.read(name)
            got = hashlib.sha1(data).hexdigest()
            if got != sha1 or len(data) != CHIP_SIZE:
                sys.exit(f"{name}: SHA1 {got} does not match MAME's {sha1} (different revision?)")
            image[offset:offset + 4 * CHIP_SIZE:4] = data
    with open(out, "wb") as f:
        f.write(image)
    print(f"wrote {out} ({len(image)} bytes), sha1 {hashlib.sha1(image).hexdigest()}")


if __name__ == "__main__":
    main()
