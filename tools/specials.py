#!/usr/bin/env python3
"""Input scripts that perform every selectable fighter's special moves.

Usage: specials.py MOVES.txt OUTDIR        write the scripts
       specials.py report OUTDIR           summarize OUTDIR/NN_KK.log per move

For each move of the 19 fighters the select screen reaches (the cursor skips
the hidden squares), writes OUTDIR/NN_KK.txt (NN = character id, KK = move) and
OUTDIR/NN_KK.moves: one fresh fight per move, so each starts at the opening
position. The script coins up two players like tools/inputs/two_player_normals.txt
(P2 joins and stays idle: Scorpion), moves P1's cursor to the fighter and picks
it. At frame START P1, facing right (B = left), does one press-triggered move of
kind 0 or 1 (specials, projectiles) from the move lists (build/umk3_l12.moves.txt,
make moves). NN_KK.moves holds "frame action/handler input", for matching the log of
  umk3 run ... --inputs NN_KK.txt --at attack_check(_box,_desc),damage_player,<action>
(make specials runs them). The report gives, per move, whether its action ran,
the attack ids attack_check or attack_check_box was called with (A0; for
attack_check_desc the descriptor address) and the damage dealt
(damage_player, A10) within WINDOW frames of the input, and for damage without an
attack id, where damage_player was called from. Attack ids index the character's
own list (make attacks). A move that ran with damage but no attack id hits some
other way; one with neither missed, or is not an attack.
"""
import os
import re
import sys

START, WINDOW = 2620, 250   # input frame; frames of log read after it
STEP = 2                     # frames a code is held, then released
# Select-screen cursor moves (right, then down) from Kitana's square, by character
# id, as tested (the cursor skips the hidden squares, so "down" is not a grid row).
GRID = {0x0F: (0, 0), 0x13: (1, 0), 0x01: (2, 0), 0x02: (3, 0), 0x03: (4, 0), 0x10: (5, 0),
        0x12: (6, 0), 0x00: (1, 1), 0x04: (5, 1), 0x07: (1, 2), 0x06: (2, 1), 0x05: (3, 1),
        0x08: (4, 1), 0x09: (5, 2), 0x0B: (2, 2), 0x0C: (3, 2), 0x0D: (4, 2), 0x0A: (1, 3),
        0x0E: (5, 3)}
# The hidden fighters' slots (picker slots 8-0Ah, row 1) are stepped over while locked;
# their scripts unlock all three before the picker moves (HIDDEN_POKES) and pick them there.
HIDDEN = {0x11: (2, 1), 0x14: (3, 1), 0x15: (4, 1)}
UNLOCKS = ("10621E0", "10621F0", "1062200")      # mileena / ermac / classic_subzero_unlocked
POKES = ",".join(f"{a}=1@2500" for a in UNLOCKS)            # (Shang Tsung's morphs into them)
HIDDEN_POKES = ",".join(f"{a}=1@1150" for a in UNLOCKS)
# IN0 / IN1 bit of each code (active low).
IN0 = {"U": 0, "D": 1, "B": 2, "F": 3, "HP": 4, "BL": 5, "HK": 6}
IN1 = {"LP": 0, "LK": 1, "RN": 2}

HEADER = """900  FFFF FFFF FFFE
906  FFFF FFFF FFFF
930  FFFF FFFF FFFE
936  FFFF FFFF FFFF
950  FFFF FFFF FFFD
956  FFFF FFFF FFFF
970  FFFF FFFF FFFD
976  FFFF FFFF FFFF
1000 FFFF FFFF FFFB
1006 FFFF FFFF FFFF
1100 FFEF FFFF FFFF
1106 FFFF FFFF FFFF
1200 FFFF FFFF FFDF
1206 FFFF FFFF FFFF
"""


def ports(codes):
    a, b = 0xFFFF, 0xFFFF
    for c in codes:
        if c in IN0:
            a &= ~(1 << IN0[c])
        else:
            b &= ~(1 << IN1[c])
    return f"{a & 0xFFFF:04X} {b & 0xFFFF:04X} FFFF"


def parse(path):
    """{char id: [(addr, input tokens, trigger codes)]} for kind 0/1 press moves."""
    lists, chars, cur, cid = {}, {}, None, None
    for line in open(path):
        m = re.match(r"== (\w\w) ", line)
        if m:
            cid = int(m.group(1), 16)
            chars[cid] = []
            continue
        m = re.match(r"  (\w+) press\s+list (\w{8})(?: = [^(]*)?(?: \(after .*\))?$", line)
        if m:
            cur = m.group(2)
            if "=" in line:
                chars[cid] += lists.get(cur, [])
                cur = None
            else:
                lists[cur] = []
            continue
        m = re.match(r"  (\w+) (press|release)\s+handler (\w{8}): custom code, inline check win\s+\d+\s+(.*\+\S+)", line)
        if m and m.group(2) == "press":
            seq = m.group(4).split()
            chars[cid].append((m.group(3), seq[:-1], seq[-1].lstrip("+").split("+")))
            cur = None
            continue
        if re.match(r"  \w+ (press|release)", line):
            cur = None
            continue
        m = re.match(r"    \w{8} kind ([01]) win\s+\d+\s+(.*?)\s+act (\w{8})", line)
        if m and cur is not None:
            seq = m.group(2).split()
            if seq[-1].startswith("+"):
                mv = (m.group(3), seq[:-1], seq[-1].lstrip("+").split("+"))
                lists[cur].append(mv)
                chars[cid].append(mv)
    return chars


ATTACK_CHECK, DAMAGE_PLAYER = 0xFFAFF400, 0xFFB000B0
ATTACK_CHECK_BOX, ATTACK_CHECK_DESC = 0xFFAFF210, 0xFFAFF3C0   # A0 = id / descriptor
CHARS = ("Kano Sonya Jax Nightwolf Sub-Zero Stryker Sindel Sektor Cyrax Kung-Lao Kabal "
         "Sheeva Shang-Tsung Liu-Kang Smoke Kitana Jade Mileena Scorpion Reptile Ermac "
         "Classic-Sub-Zero").split()


def report(out):
    for cid in sorted({**GRID, **HIDDEN}):
        names = sorted(n for n in os.listdir(out)
                       if re.fullmatch(f"{cid:02X}_\\d\\d\\.moves", n))
        if not names:
            continue
        print(f"== {cid:02X} {CHARS[cid]}")
        for name in names:
            t0, addr, *inp = open(os.path.join(out, name)).read().split()
            t0, addr = int(t0), int(addr, 16)
            ev = []                             # (frame, pc, ppc, a0, a10)
            lpath = os.path.join(out, name[:-6] + ".log")
            for line in open(lpath) if os.path.exists(lpath) else ():
                w = line.split()
                if w and w[0] == "at":
                    # at PC from PPC frame N a0 X a8 X a10 X a13 X
                    e = (int(w[5]), int(w[1], 16), int(w[3], 16), int(w[7], 16), int(w[11], 16))
                    if t0 <= e[0] < t0 + WINDOW:
                        ev.append(e)
            if not any(e[1] == addr for e in ev):   # the buttons did a normal instead
                print(f"  {' '.join(inp):22s} act {addr:08X} did not run")
                continue
            ids = sorted({f"{e[3]:X}h" for e in ev if e[1] in (ATTACK_CHECK, ATTACK_CHECK_BOX)}
                         | {f"desc {e[3]:08X}" for e in ev if e[1] == ATTACK_CHECK_DESC})
            dmg = [e for e in ev if e[1] == DAMAGE_PLAYER]
            via = sorted({f"{e[2]:08X}" for e in dmg}) if dmg and not ids else []
            print(f"  {' '.join(inp):22s} act {addr:08X} ran"
                  f"  attack {','.join(ids) or '-':10s}"
                  f"  damage {','.join(str(e[4]) for e in dmg) or '-'}"
                  + (f"  (damage_player called at {', '.join(via)})" if via else ""))


# Finishers (specials.py finishers ...): fatalities, stage fatalities, animalities,
# friendships, babalities. Each script wins the first two rounds at once (P2's
# health poked to 1, P1 put next to P2 and HP), then in the "finish him" phase
# (10622A0 = 3) puts the fighters at the distance the pre-check wants and does
# the move. Animalities first play rounds 2 and 3 (P2 wins one) and a mercy. Positions are the integer word of obj xpos (+90h) through the
# player blocks' obj pointers (p1 10609D0, p2 1061580).
FIN_KINDS = {"2": "fatality", "4": "animality", "5": "animality", "6": "friendship", "7": "babality"}
STAGE_FATALITY = "FFA27F70"
P1_OBJ, P2_OBJ, P2_HEALTH = "[10609D0]+90", "[1061580]+90", "1061610"
P1_HEALTH, P2_HP = "1060A60", "EFFF"   # P2's HP: IN0 bit 12
MERCY_ACT = 0xFF9F2190
ROUND1, ROUND2, FINISH = 2700, 3200, 3300   # fights start at frame 2552
ROUND3, MERCY, ROUND4, FINISH4 = 3800, 3900, 4150, 4250   # animalities (fight resumes ~4047)
P2_X = 0x2A0                       # P2's position for the finisher (round start: 1F0h / 2BFh)
DIST_CHECKS = {0xFF9F10D0, 0xFF9F1020}   # compare the distance with A5..A6
FATALITY_A = "FF9F8640"         # move_fatality_a (most kind 2 moves' action)
FAR = 0x120                        # distance for pre-checks without a range


def parse_finishers(path):
    """{char id: [(kind, action, pre, input tokens, trigger codes, on release, list's
    code (the event that triggers the scan), frame window)]}."""
    lists, chars, cur, cid = {}, {}, None, None
    for line in open(path):
        m = re.match(r"== (\w\w) ", line)
        if m:
            cid = int(m.group(1), 16)
            chars[cid] = []
            continue
        m = re.match(r"  (\w+) (?:press|release)\s+list (\w{8})(?: = [^(]*)?(?: \(after .*\))?$", line)
        if m:
            code, cur = m.group(1), m.group(2)
            if "=" in line:
                chars[cid] += lists.get(cur, [])
                cur = None
            else:
                lists[cur] = []
            continue
        if re.match(r"  \w+ (press|release)", line):
            cur = None
            continue
        m = re.match(r"    \w{8} kind (\d) win\s+(\d+)\s+(.*?)\s+act (\w{8})(?: pre (\w{8}))?", line)
        if m and cur is not None:
            kind, win, act, pre = m.group(1), int(m.group(2)), m.group(4), m.group(5)
            if kind == "0" and act == FATALITY_A:
                kind = "2"      # classic Sub-Zero's D D D F +HP: a fatality listed as kind 0
            if kind not in FIN_KINDS and act != STAGE_FATALITY:
                continue
            seq = m.group(3).split()
            mv = (kind, act, pre, seq[:-1], re.split(r"[+^]", seq[-1])[1:], seq[-1][0] == "^", code, win)
            lists[cur].append(mv)
            chars[cid].append(mv)
    return chars


def distance(asm, pre):
    """The distance range (lo, hi) the pre-check at `pre` wants (either may be None),
    or None: follows its straight-line code (and unconditional JRs) through the
    single-bound tests (distance_to_opp, CMPI X,A3, JRC = at least X / JRHI = at
    most X) to the shared compare with A5..A6."""
    lo = hi = None          # from MOVI ..,A5 / A6
    lo1 = hi1 = None        # single bounds
    cmp = None
    a = int(pre, 16)
    for _ in range(60):
        if a not in asm:
            break
        if a in DIST_CHECKS and lo is not None and hi is not None:   # fell through into it
            lo1, hi1 = lo if lo1 is None else max(lo, lo1), hi if hi1 is None else min(hi, hi1)
            break
        ins = asm[a]
        m = re.match(r"MOVI\s+(\w+)h,A([56])$", ins)
        if m:
            if m.group(2) == "5":
                lo = int(m.group(1), 16)
            else:
                hi = int(m.group(1), 16)
        m = re.match(r"CMPI\s+(\w+)h,A3$", ins)
        cmp = int(m.group(1), 16) if m else cmp if re.match(r"JR(C|LO|HI|LS)\b", ins) else None
        if cmp is not None and re.match(r"JR(C|LO)\b", ins):
            lo1 = cmp
        if cmp is not None and re.match(r"JRHI\b", ins):
            hi1 = cmp
        m = re.match(r"JR\s+(\S+)$", ins)
        if m:
            t = asm.get(m.group(1))
            if t in DIST_CHECKS:
                lo1, hi1 = lo if lo1 is None else max(lo, lo1), hi if hi1 is None else min(hi, hi1)
                break
            if t is None:
                break
            a = t
            continue
        if re.match(r"(JA|JUMP|RETS|RETI)\b", ins):
            break
        a = asm["next", a]
    return None if lo1 is None and hi1 is None else (lo1, hi1)


def load_asm(path):
    """{address: instruction text, label: address, ("next", address): next address}."""
    asm, prev = {}, None
    for line in open(path):
        m = re.match(r"([0-9A-F]{8}):\s+(.*?)\s*(?:;.*)?$", line)
        if m:
            a = int(m.group(1), 16)
            asm[a] = m.group(2)
            if prev is not None:
                asm["next", prev] = a
            prev = a
            continue
        m = re.match(r"(\S+):", line)
        if m and prev is not None:
            pass
    # labels: "name:" lines precede their first instruction
    lab = None
    for line in open(path):
        m = re.match(r"([^\s:;]+):(?:\s|$)", line)
        if m and not re.fullmatch(r"[0-9A-F]{8}", m.group(1)):
            lab = m.group(1)
            continue
        m = re.match(r"([0-9A-F]{8}):", line)
        if m and lab:
            asm[lab] = int(m.group(1), 16)
            lab = None
    return asm


def finishers(moves, flow, out):
    chars, asm = parse_finishers(moves), load_asm(flow)
    os.makedirs(out, exist_ok=True)
    for cid, head in select_scripts().items():
        seen = []
        for mv in chars.get(cid, []):
            if mv in seen:
                continue
            seen.append(mv)
            kind, act, pre, seq, trig, release, code, win = mv
            rng = distance(asm, pre) if pre else None
            # No range: far, so the code's attack buttons miss (a hit ends the round);
            # kind 5 wants 50h or less.
            d = 0x40 if kind == "5" else FAR
            if rng and None not in rng:
                d = (rng[0] + rng[1]) // 2
            elif rng and rng[0] is not None:
                d = rng[0] + 0x20
            elif rng:
                d = max(0x20, rng[1] - 0x20)
            # A release-triggered code holds its buttons from round 2's winning hit on
            # (pressed later, they would attack); HP wins the rounds otherwise.
            held = [code] if release else []
            hit = [c for c in held if c in ("HP", "LP", "HK", "LK")][:1] or ["HP"]
            # Animalities go through a real mercy: P2 wins round 2 (P1's health poked,
            # P2 hits), P1 round 3, mercy (D D ^RN, RN held 30h+ frames, 0A0h+ apart),
            # then P1 wins the fight again.
            mercy = kind in "45"
            last, fin = (ROUND4, FINISH4) if mercy else (ROUND2, FINISH)
            lines = list(head)
            lines += [f"{ROUND1 + 2} {ports(['HP'])}", f"{ROUND1 + 8} {ports([])}"]
            pokes = [f"{P2_HEALTH}=1@{ROUND1}", f"{P1_OBJ}={P2_X - 0x30:X}@{ROUND1}", f"{P2_OBJ}={P2_X:X}@{ROUND1}"]
            if cid in HIDDEN:
                pokes = HIDDEN_POKES.split(",") + pokes
            if mercy:
                lines += [f"{ROUND2 + 2} {P2_HP} FFFF FFFF", f"{ROUND2 + 8} {ports([])}"]
                lines += [f"{ROUND3 + 2} {ports(['HP'])}", f"{ROUND3 + 8} {ports([])}"]
                lines += [f"{MERCY - 60} {ports(['RN'])}", f"{MERCY} {ports(['RN', 'D'])}",
                          f"{MERCY + 2} {ports(['RN'])}", f"{MERCY + 8} {ports(['RN', 'D'])}",
                          f"{MERCY + 10} {ports(['RN'])}", f"{MERCY + 16} {ports([])}"]
                pokes += [f"{P1_HEALTH}=1@{ROUND2}", f"{P1_OBJ}={P2_X - 0x30:X}@{ROUND2}", f"{P2_OBJ}={P2_X:X}@{ROUND2}"]
                pokes += [f"{P2_HEALTH}=1@{ROUND3}", f"{P1_OBJ}={P2_X - 0x30:X}@{ROUND3}", f"{P2_OBJ}={P2_X:X}@{ROUND3}"]
                pokes += [f"{P2_OBJ}={P2_X:X}@{MERCY - 10}", f"{P1_OBJ}={P2_X - 0xB0:X}@{MERCY - 10}"]
            rheld = [c for c in held if c != "BL"]          # BL would block the hit
            lines += [f"{last + 2} {ports(hit + rheld)}", f"{last + 8} {ports(rheld)}"]
            pokes += [f"{P2_HEALTH}=1@{last}", f"{P1_OBJ}={P2_X - 0x30:X}@{last}", f"{P2_OBJ}={P2_X:X}@{last}"]
            # BL held through a code with U keeps P1 from jumping; it is let go
            # before the end (the move may not allow it). The other trigger codes
            # (buttons the move lets be held) go down first, then the list's own code.
            # Steps are spread over the frame window, so attacks in the code end first.
            # Friendships and babalities fail once BL was pressed (finisher_precheck reads
            # the frame of the last BL press, 1062490/10624A0): no guard, no BL.
            # A code of buttons ends with the trigger press itself (press_hist holds
            # it when the scan runs), so that last element is not pressed twice.
            inp = " ".join(seq) + (" ^" if release else " +") + "+".join(trig)
            if seq and seq[-1] == code:
                seq = seq[:-1]
            guard = ["BL"] if "U" in seq and kind not in "67" else []
            mods = [c for c in trig if c != code and not (c == "BL" and kind in "67")]
            # A code read from press_hist (its newest code a button) must not get extra
            # presses: its last button stays down if the move lets it be held, the other
            # trigger buttons are not pressed. A stick code holds them all along (some
            # pre-checks want them held: sub_FF9D6EC0, "hold BL+RN, D D F U").
            if seq and seq[-1] not in ("U", "D", "B", "F"):
                mods = [seq[-1]] if seq[-1] in mods else []
            else:
                held = held + [c for c in mods if c not in held]
            gap = max(2 * STEP, (win - 8) // max(1, len(seq)))
            t = fin
            lines.append(f"{t - 4} {ports(guard + held)}")
            # A last D stays down too: some pre-checks read the stick (Sonya's friendship
            # B F B D +RN wants down held, sub_FF826E50).
            last = seq[-1:] if seq[-1:] == ["D"] != [code] or seq[-1:] and seq[-1] in mods else []
            for i, c in enumerate(seq):
                lines.append(f"{t} {ports(guard + held + [c])}")
                if not (i == len(seq) - 1 and last):
                    lines.append(f"{t + STEP} {ports(guard + held)}")
                t += gap
            # The guard lets go first (the trigger may be BL itself).
            if release:
                lines += [f"{t} {ports(mods + last)}"]
            else:
                lines += [f"{t} {ports(held + mods + last)}", f"{t + 2} {ports(held + mods + last + [code])}"]
            lines.append(f"{t + 10} {ports([])}")
            pokes += [f"{P2_OBJ}={P2_X:X}@{fin - 10}", f"{P1_OBJ}={P2_X - d:X}@{fin - 10}"]
            base = os.path.join(out, f"{cid:02X}_{len(seen) - 1:02d}")
            what = "stage fatality" if act == STAGE_FATALITY else FIN_KINDS[kind]
            with open(base + ".txt", "w") as f:
                f.write(f"# specials.py finishers: character {cid:02X}: {what} {inp}\n")
                f.write("\n".join(lines) + "\n")
            with open(base + ".moves", "w") as f:
                f.write(f"{fin} {act} {pre or '-'} {d:X} {what.replace(' ', '_')} {inp}\n")
            with open(base + ".pokes", "w") as f:
                f.write(",".join(pokes) + "\n")


def freport(out):
    """Per finisher: did the pre-check pass (C set at FF9F2060) and did the action run."""
    for cid in sorted({**GRID, **HIDDEN}):
        names = sorted(n for n in os.listdir(out) if re.fullmatch(f"{cid:02X}_\\d\\d\\.moves", n))
        if not names:
            continue
        print(f"== {cid:02X} {CHARS[cid]}")
        for name in names:
            t0, act, pre, d, what, *inp = open(os.path.join(out, name)).read().split()
            t0, act = int(t0), int(act, 16)
            pre = None if pre == "-" else int(pre, 16)
            ev, states, allev = [], [], []
            lpath = os.path.join(out, name[:-6] + ".log")
            for line in open(lpath) if os.path.exists(lpath) else ():
                w = line.split()
                if w and w[0] == "at":
                    allev.append((int(w[1], 16), int(w[3], 16)))
                if w and w[0] == "at" and int(w[5]) >= t0:
                    ev.append((int(w[1], 16), int(w[3], 16)))
                elif w and w[0] == "watch" and w[1] == "01060960" and int(w[4]) >= t0:
                    states.append(w[2].split("->")[1].lstrip("0") or "0")
            ran = any(e[0] == act for e in ev)
            called = [i for i, e in enumerate(ev) if e[0] == pre]
            passed = any(e[0] == 0xFF9F2060 for e in ev[called[0]:]) if called else False
            res = ("ran" if ran else "not matched" if not called and pre
                   else "pre-check passed, kind checks failed" if passed or not pre else "pre-check failed")
            if what == "animality":
                res += ", after mercy" if any(e[0] == MERCY_ACT for e in allev) else ", mercy did not run"
            print(f"  {what.replace('_', ' '):15s} {' '.join(inp):24s} act {act:08X} dist {d:>3s}h  {res}"
                  + (f"  states {','.join(states)}" if ran and states else ""))


def select_scripts():
    """{char id: input lines that coin up, join P2 and pick the character}."""
    heads = {}
    for cid, (right, down) in {**GRID, **HIDDEN}.items():
        head, t = [HEADER.rstrip("\n")], 1260
        for code, n in (("F", right), ("D", down)):
            for _ in range(n):
                head += [f"{t} {ports([code])}", f"{t + 4} {ports([])}"]
                t += 20
        head += [f"{t + 20} {ports(['HP'])}", f"{t + 26} {ports([])}"]
        heads[cid] = head
    return heads


def main():
    if sys.argv[1] == "report":
        return report(sys.argv[2])
    if sys.argv[1] == "finishers":
        return finishers(*sys.argv[2:5])
    if sys.argv[1] == "freport":
        return freport(sys.argv[2])
    chars = parse(sys.argv[1])
    out = sys.argv[2]
    os.makedirs(out, exist_ok=True)
    for cid, head in select_scripts().items():
        seen = []
        for addr, seq, trig in chars.get(cid, []):
            if (addr, seq, trig) in seen:
                continue
            seen.append((addr, seq, trig))
            # The trigger (trig[0], the list's code) is the last element of a code that
            # ends with it; BL held through U keeps P1 on the ground where allowed.
            press = seq[:-1] if seq and seq[-1] == trig[0] else seq
            guard = ["BL"] if "U" in press and "BL" in trig else []
            lines, t = list(head), START
            for c in press:
                lines += [f"{t} {ports(guard + [c])}", f"{t + STEP} {ports(guard)}"]
                t += 2 * STEP
            lines += [f"{t} {ports(trig)}", f"{t + 6} {ports([])}"]
            base = os.path.join(out, f"{cid:02X}_{len(seen) - 1:02d}")
            with open(base + ".txt", "w") as f:
                f.write(f"# specials.py: character {cid:02X}: {' '.join(seq)} +{'+'.join(trig)}\n")
                f.write("\n".join(lines) + "\n")
            with open(base + ".moves", "w") as f:
                f.write(f"{START} {addr} {' '.join(seq)} +{'+'.join(trig)}\n")
            with open(base + ".pokes", "w") as f:
                f.write((HIDDEN_POKES if cid in HIDDEN else POKES) + "\n")


if __name__ == "__main__":
    main()
