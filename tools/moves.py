#!/usr/bin/env python3
"""Dump the special-move lists: for each character and button, the moves its
press/release handler checks, with their input sequences.

Usage: moves.py PROG.bin [--entries FILE] > build/umk3_l12.moves.txt

--entries FILE writes every handler, action and pre-check routine address, one
per line, for flow.py --entries: the game jumps to them, so they are code
(flow.py's scan of data pointers misses some).

Tables (see symbols.txt): button_press_moves / button_release_moves hold a
long per button (0 HP 1 LP 2 BL 3 HK 4 LK 5 RN; the press table also has 6 up
and 7 down, for stick events; 8/9 left/right are empty) pointing at a long per
character id (0-17h), each a handler `MOVI movelist,A14; JR special_move_scan`.
A move list entry is 160h bits; the list ends with a 0 long:
  +00h, +20h  buttons that may be held, as P1 / P2 input bits (IN1 << 16 | IN0):
              the move fails if this side holds any other (FF9D6FA0); extra ones
              are printed as +HP+LK (pressed together)
  +40h  kind (word, move_kind_table)
  +50h  pre-check routine or 0         +70h  action routine
  +90h  frame window                   +A0h  sequence when facing right
  +100h sequence when facing left (6 words each, 0-terminated, newest first)
Sequence codes: 0-5 buttons as above, 6 up, 7 down, 8 left, 9 right.
Printed oldest first, with left/right as B/F for the facing-right copy.

Handlers that are custom code are shown as such; when they start with an
inline check (MOVI mask,A0; MOVI mask,A1; MOVI sequence,A11; CALLR
match_input_seq) that sequence is printed too. A handler that runs a check
first (CALLR check, maybe JRC elsewhere, then MOVI list,A14) is read as that
list, noted "after the check".
"""
import struct
import sys

ROM_BASE = 0xFF800000
PRESS, RELEASE = 0xFF9CD620, 0xFF9D2210
MATCH_INPUT_SEQ = 0xFF9CD0B0
MORPH = 0xFF9D8DD0              # Shang Tsung's morph, A9 = character id
CHARS = ("Kano Sonya Jax Nightwolf Sub-Zero Stryker Sindel Sektor Cyrax Kung-Lao Kabal "
         "Sheeva Shang-Tsung Liu-Kang Smoke Kitana Jade Mileena Scorpion Reptile Ermac "
         "Classic-Sub-Zero Human-Smoke Noob-Saibot").split()
BUTTONS = "HP LP BL HK LK RN".split()
# P1 input bits (IN1 << 16 | IN0) of each button; P2's are these << 8 (IN0) / << 4 (IN1).
P1_BITS = {"HP": 0x10, "BL": 0x20, "HK": 0x40, "LP": 0x10000, "LK": 0x20000, "RN": 0x40000}


def p2_bits(m):
    return (m & 0xFFFF) << 8 | (m >> 16) << 20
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

    def callr_target(a):
        # CALLR: 0D3Fh, then a signed word displacement in words from the next instruction.
        return (a + 32 + struct.unpack("<h", struct.pack("<H", w(a + 16)))[0] * 16) & 0xFFFFFFFF

    def movi_target(handler):
        # MOVI IL,A14: opcode 09EEh, then the 32-bit immediate.
        if w(handler) != 0x09EE:
            return None
        return w(handler + 16) | w(handler + 32) << 16

    def morph(act):
        # Shang Tsung's morphs: MOVK n,A9 (0001 10nn nnn0 1001) or CLR A9 (5729h,
        # Kano: MOVK cannot load 0); JR to MORPH.
        op = w(act)
        if op & 0xFC1F != 0x1809 and op != 0x5729:
            return ""
        j = w(act + 16)
        if j & 0xFF00 != 0xC000 or not j & 0xFF:
            return ""
        if (act + 32 + struct.unpack("b", bytes([j & 0xFF]))[0] * 16) & 0xFFFFFFFF != MORPH:
            return ""
        n = 0 if op == 0x5729 else (op >> 5) & 31 or 32
        return f"  morph {CHARS[n] if n < len(CHARS) else hex(n)}"

    seen = {}
    entries = set()
    for c, name in enumerate(CHARS):
        print(f"== {c:02X} {name}")
        for table, kind in ((PRESS, "press"), (RELEASE, "release")):
            for b, bname in enumerate(BUTTONS + (["U", "D"] if table == PRESS else [])):
                h = l(l(table + 32 * b) + 32 * c)
                if not h:
                    continue
                entries.add(h)
                lst = movi_target(h)
                pre_note = ""
                if lst is None:
                    # CALLR check; JRC elsewhere; MOVI list,A14; JR special_move_scan
                    # (Shang Tsung's LP/BL/D: a held-button morph first).
                    if w(h) == 0x0D3F and w(h + 48) == 0x09EE:
                        lst = movi_target(h + 48)
                        pre_note = f" (after the check {callr_target(h):08X})"
                    # CALLR check; MOVI list,A14 (Sub-Zero's LP: the check jumps away itself
                    # when it starts the slide, else returns).
                    elif w(h) == 0x0D3F and w(h + 32) == 0x09EE:
                        lst = movi_target(h + 32)
                        pre_note = f" (after the check {callr_target(h):08X})"
                if lst is None:
                    regs, a = {}, h
                    while w(a) & 0xFFE0 in (0x09C0, 0x09E0):   # MOVI IW/IL to an A register
                        op = w(a)
                        if op & 0x20:
                            regs[op & 15], a = w(a + 16) | w(a + 32) << 16, a + 48
                        else:
                            regs[op & 15], a = struct.unpack("<h", struct.pack("<H", w(a + 16)))[0] & 0xFFFFFFFF, a + 32
                    if {0, 1, 11} <= regs.keys() and w(a) == 0x0D3F and callr_target(a) == MATCH_INPUT_SEQ:
                        mask, sq = regs[0], regs[11]
                        combo = "".join("+" + b for b in BUTTONS[:6] if mask & P1_BITS[b] and b != bname)
                        trig = ('+' if kind == 'press' else '^') + bname + combo
                        print(f"  {bname} {kind:7s} handler {h:08X}: custom code, inline check "
                              f"win {w(sq):3d}  {seq(sq + 16)} {trig}")
                    else:
                        print(f"  {bname} {kind:7s} handler {h:08X}: custom code")
                    continue
                if lst in seen:
                    print(f"  {bname} {kind:7s} list {lst:08X} = {seen[lst]}{pre_note}")
                    continue
                seen[lst] = f"{name} {bname} {kind}"
                print(f"  {bname} {kind:7s} list {lst:08X}{pre_note}")
                a = lst
                while l(a):
                    pre = l(a + 0x50)
                    entries.update(x for x in (pre, l(a + 0x70)) if x)
                    mask = l(a)
                    assert bname not in P1_BITS or mask & P1_BITS[bname] or kind == "release", hex(a)
                    combo = "".join("+" + b for b in BUTTONS if mask & P1_BITS[b] and b != bname)
                    print(f"    {a:08X} kind {w(a + 0x40):X} win {w(a + 0x90):3d}  "
                          f"{seq(a + 0xA0) + ' ' + ('+' if kind == 'press' else '^') + bname + combo:28s}"
                          f" act {l(a + 0x70):08X}" + (f" pre {pre:08X}" if pre else "")
                          + morph(l(a + 0x70)))
                    if p2_bits(mask) != l(a + 0x20):
                        print(f"      (P2 buttons {l(a + 0x20):08X}, not {p2_bits(mask):08X}: P2 may not hold the button P1 may)")
                    if seq(a + 0x100).translate(str.maketrans("BF", "FB")) != seq(a + 0xA0):
                        print(f"      (facing left: {seq(a + 0x100)})")
                    if w(a + 0xA0 + 16 * 5):
                        # match_input_seq reads codes until a 0: a full facing-right field
                        # runs on into the facing-left copy.
                        print(f"      (no 0 after 6 codes: facing right, the matcher reads"
                              f" {seq(a + 0x100)} {seq(a + 0xA0)})")
                    a += 0x160
    if "--entries" in sys.argv:
        with open(sys.argv[sys.argv.index("--entries") + 1], "w") as f:
            f.writelines(f"{x:08X}\n" for x in sorted(entries))


if __name__ == "__main__":
    main()
