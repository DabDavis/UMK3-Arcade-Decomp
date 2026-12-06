#!/usr/bin/env python3
"""Print a `umk3 run --poke` list that sends a sleeping process to ADDR.

Usage: proc_jump.py [--call|--ja] [--pre ADDR]... PROC ADDR FRAME [A8=V] [A9=V] [A10=V] [A11=V]

PROC is a process address (hex), or [VAR] for a RAM long holding one
(p1_proc [1060A10], p2_proc [10615C0]). At FRAME the process's sleep count
(+30h) becomes 1 and its saved A7 (+E0h, the wake-up address) ADDR, so it
runs ADDR the next time the process list runs, with its own stack (A12)
and A13. Saved registers (process_sleep's MMTM at +40h: A12 A11 A10 A9 A8
A7) can be set too. Used to run code nothing calls (unref_*).

--call (PROC a process address): for a subroutine ending in RETS. A stub
is written into the process block at +400h (CALLA ADDR, then MOVK 1,A0 /
CALLA process_sleep / JA back: asleep for good) and the process woken
there, so ADDR runs once and the process then idles.

--ja: the same for code entered GETPC / JA and left by MMFM A12,A7 /
EXGPC A7 (moves, screens): the stub pushes its own return address on A12
(MOVI ret,A7 / MOVE A7,-*A12,1 / JA ADDR) and then idles.

--pre ADDR (with --call / --ja): the stub first CALLAs ADDR (e.g.
screen_reset_hud FF9B6460). With a stub, register values (A0-A11) are
MOVI'd by it after the --pre calls, instead of poked into the saved
registers (A8-A11 only without a stub).
"""
import sys

SAVED = {'A11': 0x60, 'A10': 0x80, 'A9': 0xA0, 'A8': 0xC0, 'A7': 0xE0}
MOVI = {'A%d' % n: 0x09E0 + n for n in range(12)}
PROCESS_SLEEP = 0xFF9697F0


def lo(v):
    return v & 0xFFFF


def hi(v):
    return v >> 16


def main():
    args = sys.argv[1:]
    call, pre = None, []
    while args and args[0].startswith('--'):
        if args[0] in ('--call', '--ja'):
            call = args.pop(0)
        elif args[0] == '--pre':
            args.pop(0)
            pre.append(int(args.pop(0), 16))
        else:
            sys.exit(__doc__)
    if len(args) < 3 or (pre and not call):
        sys.exit(__doc__)
    proc, addr, frame = args[0], int(args[1], 16), int(args[2])
    regs = {}
    for a in args[3:]:
        r, v = a.split('=')
        regs[r.upper()] = int(v, 16)
    stub = []
    if call:
        base = int(proc, 16) + 0x400
        words = []
        for p in pre:
            words += [0x0D5F, lo(p), hi(p)]
        for r, v in regs.items():
            words += [MOVI[r], lo(v), hi(v)]
        regs = {}
        if call == '--call':
            words += [0x0D5F, lo(addr), hi(addr)]
            sleep = base + 0x10 * len(words)
        else:
            sleep = base + 0x10 * (len(words) + 7)
            words += [0x09E7, lo(sleep), hi(sleep), 0xA2EC, 0xC080, lo(addr), hi(addr)]
        words += [0x1820, 0x0D5F, lo(PROCESS_SLEEP), hi(PROCESS_SLEEP), 0xC080, lo(sleep), hi(sleep)]
        stub = ['%X=%X@%d' % (base + 0x10 * i, w, frame) for i, w in enumerate(words)]
        addr = base
    regs['A7'] = addr
    if proc.startswith('['):
        at = lambda off: '%s+%X' % (proc, off)
    else:
        b = int(proc, 16)
        at = lambda off: '%X' % (b + off)
    out = ['%s=1@%d' % (at(0x30), frame)]
    for r, v in regs.items():
        off = SAVED[r]
        out.append('%s=%X@%d' % (at(off), lo(v), frame))
        out.append('%s=%X@%d' % (at(off + 0x10), hi(v), frame))
    print(','.join(stub + out))


main()
