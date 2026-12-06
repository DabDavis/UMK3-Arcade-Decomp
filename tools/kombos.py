#!/usr/bin/env python3
"""List each fighter's kombo strings (the steps close_hp and close_kick walk).
Usage: kombos.py PROG.bin > build/umk3_l12.kombos.txt

close_hp (FF9F2880) and close_kick (FF9F2410) take a per-character root from
FF9F2BA0 / FF9F2EA0 (char_long) and walk step records from FF9F7340. A node is
a run of 70h-bit records, the alternatives tried in order (close_hp_buttons);
bit 15 of a record's first word marks the last one. A record:
  +00h  low byte: the window in frames (anim_count; the press must land in its
        last frames, after the previous step's animation); bit 15: last
  +10h  the step's animation (close_anim_segment: high byte segment, low byte
        frames); 1111h = a special: +50h is then the handler (do_close_hp_special)
  +20h  low byte: the button (button_frame_ptrs: 0 HP 1 LP 2 BL 3 HK 4 LK 5 RN)
  +30h  the animation when the string ends here
  +40h  high byte: the attack descriptor (combo_descs FFAFE240 index; tools/
        attacks.py's kombo table gives its hit reaction); low byte: a stick
        condition (FF9F8230 table: 1 back, 2 kombo_cond_df, 3 toward,
        4 down, 5 close_hp_half_dmg_3, 6 up, 7 never, 8 close_hp_half_dmg);
        printed B+ DF+ F+ D+ U+ never+ before the button, "h3:" for 5 (half
        damage once the victim took 3 hits; no stick) and "h:" for 8 (always
        half; no string uses it)
  +50h  long: the next node, or (positive) the frames to wait at the end
Found for react_kombo_19 (session 79): Sheeva's HP HP LP F+HP (tools/inputs/
moves/sheeva_kombo); a press 2 frames before the window's last frame works.
tools/kombo_runs.py (make kombo_runs, session 82) plays every string.
"""
import struct
import sys

ROM_BASE = 0xFF800000
ROOTS = ((0xFF9F2BA0, "close HP"), (0xFF9F2EA0, "close kick"))   # kombo_roots_hp, kombo_roots_kick
BUTTONS = ["HP", "LP", "BL", "HK", "LK", "RN"]
COND = {0: "", 1: "B+", 2: "DF+", 3: "F+", 4: "D+", 5: "h3:", 6: "U+", 7: "never+", 8: "h:"}
CHARS = ("Kano Sonya Jax Nightwolf Sub-Zero Stryker Sindel Sektor Cyrax Kung-Lao Kabal "
         "Sheeva Shang-Tsung Liu-Kang Smoke Kitana Jade Mileena Scorpion Reptile Ermac "
         "Classic-Sub-Zero Human-Smoke Noob-Saibot Motaro Shao-Kahn").split()


def main():
    rom = open(sys.argv[1], "rb").read()

    def w(a):
        return struct.unpack_from("<H", rom, (a - ROM_BASE) // 8)[0]

    def l(a):
        return struct.unpack_from("<I", rom, (a - ROM_BASE) // 8)[0]

    def walk(a, path, out, depth=0):
        while depth < 12:
            first, anim, btn, _end, dc = (w(a + 16 * k) for k in range(5))
            nxt = l(a + 0x50)
            step = f"{COND.get(dc & 255, '?')}{BUTTONS[btn & 255] if (btn & 255) < 6 else '?'}"
            step += f"[{dc >> 8:X}]" if anim != 0x1111 else f"[special {nxt:08X}]"
            p = path + [step]
            if anim == 0x1111 or nxt < 0x80000000:
                out.append(p)
            else:
                walk(nxt, p, out, depth + 1)
            if first & 0x8000:
                return
            a += 0x70

    for table, starter in ROOTS:
        print(f"== after {starter} (roots {table:08X}): steps as stick+button[combo_descs index]")
        seen = {}
        for c, name in enumerate(CHARS[:0x18]):
            root = l(table + 32 * c)
            if root in seen:
                print(f"  {c:02X} {name:16s} as {seen[root]}")
                continue
            seen[root] = name
            out = []
            walk(root, [], out)
            for i, p in enumerate(out):
                print(f"  {c:02X} {name if i == 0 else '':16s} {starter.split()[1].upper()} " + " ".join(p))


if __name__ == "__main__":
    main()
