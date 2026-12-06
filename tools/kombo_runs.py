#!/usr/bin/env python3
"""Play every kombo string tools/kombos.py lists and report how many hits land.

Usage: kombo_runs.py KOMBOS.txt OUTDIR [-j N] [CHAR...]

For each fighter with a make specials base (build/specials/NN_00), each string
(close HP or close kick (LK) opener, then its steps) is played against an idle
P2: P1 walks forward 2600-2660, presses the opener at 2662, then each step's
button once (one frame), with the step's stick held from 2 frames before (a
stick change on the press frame fails the condition; DF: D, D+F, F 2 frames
each, for kombo_cond_df; "never" steps get none).

How a step is taken (session 82): after a step starts, the kombo loop
(FF9F7340) waits out its animation, then calls close_hp_buttons once a frame
for the window (record +00h low byte, 9) at FF9F7610. A press anywhere from
the step's start (kombo_press_clear) to the window's end is taken. Mashing
with one-frame releases does not work: a release must last 2+ frames to be
seen, so pressed/released/pressed... reads as one hold (only the first press
sets the press frame). So each step's window is read
from the FF9F7610 calls of the run that ends with the previous step (`umk3 run
--at`), and the press goes in at the window's first frame (then 3 before, 3
and 6 after if no hit follows). Hits are react_common (FFAEE630) calls. -j N
runs in parallel (default 8); strings sharing a prefix share its runs.

Writes OUTDIR/<NN>_<h|k><i>.txt / .pokes (the scripts of the full strings),
.pcs / .jumps (their traces) and OUTDIR/report.txt: one line per string,
"name opener steps: hits/expected", the damage (P2's health 1061610, A6h
full, per hit), the hit frames and the press frames.
"""
import concurrent.futures
import os
import re
import subprocess
import sys
import threading

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from move_script import base_lines, word  # noqa: E402

RUN = ["target/release/umk3", "run", "build/umk3_l12_prog.bin"]
DEV = ["--gfx", "build/umk3_l12_gfx.bin", "--snd", "build/umk3_snd.bin", "--pic", "build/umk3_pic.bin",
       "--cmos", "build/mame/cmos.bin"]
STEPS_PER_FRAME = 62000
FIRST = 2662          # the opener's press (after the walk-in)
P2_HEALTH = 0x1061610
STICKS = {"B": "B", "F": "F", "D": "D", "U": "U", "DF": "DF"}


def parse(path):
    """[(char, opener, [(stick, button, label)...])]; opener "HP" or "KICK" (close LK)."""
    out, section = [], None
    for line in open(path):
        if line.startswith("=="):
            section = "HP" if "close HP" in line else "KICK"
            continue
        m = re.match(r"  ([0-9A-F]{2}) (.{16}) (.*)", line.rstrip("\n"))
        if not m:
            continue
        char, rest = m.group(1), m.group(3).split()
        if rest[0] == "as":
            continue        # the same root as an earlier fighter's
        steps = []
        for s in re.finditer(r"(?:h3?:)?([A-Za-z?]+\+)?([A-Z]+)\[[^]]*\]", " ".join(rest[1:])):
            stick = (s.group(1) or "")[:-1]
            steps.append((STICKS.get(stick, ""), s.group(2), s.group(0)))
        out.append((char, section, steps))
    return out


def script(char, opener, steps, times, end):
    """Input lines: the base's coin-up and picker, the walk, then one press per step."""
    pre, _ = base_lines(f"{char}_00")
    lines = [l for l in pre if l.strip() and not l.startswith("#")]
    ev = {2600: ["F"], 2660: []}
    seq = [("", "HP" if opener == "HP" else "LK")] + [(s, b) for s, b, _ in steps]
    for t, (stick, button) in zip([FIRST] + times, seq):
        if stick == "DF":
            ev.update({t - 6: ["D"], t - 4: ["D", "F"], t - 2: ["F"], t: ["F", button], t + 1: ["F"]})
        elif stick:
            ev.update({t - 2: [stick], t: [stick, button], t + 1: [stick]})
        else:
            ev.update({t: [button], t + 1: []})
        ev.setdefault(t + 2, [])
    ev[end] = []
    for t in sorted(ev):
        lines.append(f"{t} {word(ev[t])}\n")
    return lines


def run(name, outdir, char, opener, steps, times, end, trace=False):
    """(hits, window frames) of one run: react_common and close_hp_buttons-loop frames."""
    txt = os.path.join(outdir, name + ".txt")
    with open(txt, "w") as f:
        f.writelines(script(char, opener, steps, times, end))
    pokes = open(f"build/specials/{char}_00.pokes").read().strip()
    with open(os.path.join(outdir, name + ".pokes"), "w") as f:
        f.write(pokes + "\n")
    cmd = RUN + [str((end + 20) * STEPS_PER_FRAME)] + DEV + ["--inputs", txt, "--at", "FFAEE630,FF9F7610"]
    if pokes:
        cmd += ["--poke", pokes]
    if trace:
        cmd += ["--pcs", os.path.join(outdir, name + ".pcs"), "--jumps", os.path.join(outdir, name + ".jumps"),
                "--watch", f"{P2_HEALTH:X}"]
    out = subprocess.run(cmd, capture_output=True, text=True).stdout
    damage = [int(m.group(1), 16) - int(m.group(2), 16) for m in re.finditer(
        rf"^watch 0*{P2_HEALTH:X} ([0-9A-F]+)->([0-9A-F]+) frame (\d+)", out, re.M) if int(m.group(3)) >= FIRST]
    hits, win = [], []
    for m in re.finditer(r"^at (FFAEE630|FF9F7610) from \S+ frame (\d+)", out, re.M):
        f = int(m.group(2))
        if f >= FIRST:
            (hits if m.group(1) == "FFAEE630" else win).append(f)
    return (hits, win, damage) if trace else (hits, win)


def next_window(hits, win):
    """The first frame of the window after the last hit (close_hp_buttons-loop frames)."""
    w = [f for f in win if not hits or f > hits[-1]]
    return w[0] if w else None


def main():
    args = sys.argv[1:]
    jobs = 8
    if "-j" in args:
        i = args.index("-j")
        jobs = int(args[i + 1])
        del args[i:i + 2]
    kombos, outdir, only = args[0], args[1], set(args[2:])
    os.makedirs(outdir, exist_ok=True)
    strings = [s for s in parse(kombos)
               if os.path.exists(f"build/specials/{s[0]}_00.txt") and (not only or s[0] in only)]
    names, count = [], {}
    for char, opener, _ in strings:
        k = f"{char}_{'h' if opener == 'HP' else 'k'}"
        count[k] = count.get(k, -1) + 1
        names.append(f"{k}{count[k]}")
    memo, locks, glock = {}, {}, threading.Lock()

    def attempt(i, times):
        char, opener, steps = strings[i]
        key = (char, opener, tuple(x[2] for x in steps[:len(times)]), tuple(times))
        with glock:
            lock = locks.setdefault(key, threading.Lock())
        with lock:
            if key not in memo:
                end = (times[-1] if times else FIRST) + 45
                memo[key] = run(f"try_{names[i]}_{len(times)}_{threading.get_ident()}", outdir, char, opener,
                                steps[:len(times)], times, end)
        return memo[key]

    def solve(i):
        """Press times for string i, one step at a time; (times, hits, failed step or None)."""
        steps = strings[i][2]
        times = []
        hits, win = attempt(i, times)
        if not hits:
            return times, hits, 0
        while len(times) < len(steps):
            w = next_window(hits, win)
            if w is None:
                return times, hits, len(times) + 1
            for d in (0, -3, 3, 6):
                h, wn = attempt(i, times + [w + d])
                if len(h) > len(hits):
                    times.append(w + d)
                    hits, win = h, wn
                    break
            else:
                return times, hits, len(times) + 1
        return times, hits, None

    with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        results = list(pool.map(solve, range(len(strings))))

        def final(i):
            char, opener, steps = strings[i]
            times = results[i][0]
            end = (times[-1] if times else FIRST) + 45
            h, _, dmg = run(names[i], outdir, char, opener, steps[:len(times)], times, end, trace=True)
            return h, dmg
        finals = list(pool.map(final, range(len(strings))))
    for f in os.listdir(outdir):
        if f.startswith("try_"):
            os.remove(os.path.join(outdir, f))
    with open(os.path.join(outdir, "report.txt"), "w") as rep:
        for i, (char, opener, steps) in enumerate(strings):
            times, _, failed = results[i]
            h, dmg = finals[i]
            want = len(steps) + 1
            label = f"{names[i]:7s} {opener} " + " ".join(x[2] for x in steps)
            note = f"  stops at step {failed}" if failed is not None else ""
            rep.write(f"{label:58s} {len(h)}/{want}  damage {sum(dmg):3d} ({'+'.join(map(str, dmg))})"
                      f"  hits {' '.join(map(str, h))}  presses {' '.join(map(str, [FIRST] + times))}{note}\n")
    print(open(os.path.join(outdir, "report.txt")).read())


if __name__ == "__main__":
    main()
