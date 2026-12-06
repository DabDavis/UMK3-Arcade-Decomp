#!/usr/bin/env python3
"""Code-following (recursive-descent) disassembler for the UMK3 program ROM.

Reads the per-address decode table from `tms34010-dasm --table`, follows
control flow from the interrupt/trap vectors, then tries code pointers found
in MOVI immediates as weaker entry points (kept only if they decode cleanly).

Writes:
  OUT.asm    listing: labelled code, data as DW/DL rows, xref comments
  OUT.funcs  one row per subroutine/entry: address, kind, callers
  stdout     coverage statistics

Usage: flow.py TABLE.tsv SYMBOLS.txt OUT_PREFIX PROG.bin [--why ADDR] [--entries PCS_FILE...]
       [--jumps JUMPS_FILE...]   (umk3 run --jumps: observed register-jump targets)
"""
import re
import sys
from collections import defaultdict

ROM_BASE = 0xFF800000
ROM_END = 0x100000000          # exclusive, bit address
VECTOR_TOP = 0xFFFFFFE0        # trap 0 (reset); trap n is at VECTOR_TOP - 32*n
NUM_TRAPS = 32

HEX_TARGET = re.compile(r"([0-9A-F]+)h$")


class Insn:
    __slots__ = ("addr", "length", "flags", "text", "mnem")

    def __init__(self, addr, length, flags, text):
        self.addr, self.length, self.flags, self.text = addr, length, flags, text
        self.mnem = text.split(" ", 1)[0]


def load_table(path):
    table = {}
    with open(path) as f:
        for line in f:
            a, ln, fl, text = line.rstrip("\n").split("\t", 3)
            table[int(a, 16)] = Insn(int(a, 16), int(ln), int(fl, 16), text.rstrip())
    return table


def in_rom(a):
    return ROM_BASE <= a < ROM_END and a % 16 == 0


def target_of(insn):
    m = HEX_TARGET.search(insn.text)
    return int(m.group(1), 16) if m else None


def target_of_operand(op):
    m = HEX_TARGET.search(op)
    return int(m.group(1), 16) if m else None


def operands(insn):
    parts = insn.text.split(None, 1)
    return [o.strip() for o in parts[1].split(",")] if len(parts) > 1 else []


def movi_const(insn, reg):
    """If insn is MOVI <rom addr>,reg return the address."""
    if insn is not None and insn.mnem == "MOVI":
        ops = operands(insn)
        if len(ops) == 2 and ops[1] == reg:
            m = HEX_TARGET.search(ops[0])
            if m and in_rom(int(m.group(1), 16)):
                return int(m.group(1), 16)
    return None


def pops_from_process_stack(insn, reg):
    """MMFM A12,...reg...  or  MOVE *A12+,reg,1: reg was just popped."""
    if insn is None:
        return False
    ops = operands(insn)
    if insn.mnem == "MMFM" and ops and ops[0] == "A12":
        return reg in ops[1:] or any("-" in o and reg[0] == o[0] for o in ops[1:])
    return insn.mnem == "MOVE" and len(ops) >= 2 and ops[0] == "*A12+" and ops[1] == reg


def classify(insn, prev, rom_word, call_ret):
    """Return (kind, target, falls_through).

    prev:     the previous instruction on this path (or None)
    call_ret: return address set up by a pending GETPC/ADDI (process-stack call)

    kind: 'bad' undecodable, 'jump', 'cjump', 'call', 'icall' (indirect call),
          'ijump' (indirect jump), 'ret', or 'op' (ordinary instruction).
    """
    m = insn.mnem
    if m == "DW":
        return "bad", None, False
    if m in ("RETS", "RETI", "RETM"):
        return "ret", None, False
    if m in ("EXGPC", "JUMP", "CALL"):
        reg = operands(insn)[0]
        const = movi_const(prev, reg)
        if const is not None:
            # MOVI target,Rn ; EXGPC/CALL Rn  -> call (link register / stack)
            # MOVI target,Rn ; JUMP Rn         -> jump
            return ("jump", const, False) if m == "JUMP" else ("call", const, True)
        if m == "CALL":
            return "icall", None, True
        if m == "EXGPC" and pops_from_process_stack(prev, reg):
            return "ret", None, False           # MMFM A12,A7 ; EXGPC A7
        if call_ret is not None and m == "JUMP":
            return "icall", None, False         # process-stack call via register
        # Unknown EXGPC / JUMP: often a link-register return; stop here.
        return "ijump", None, False
    if m in ("CALLA", "CALLR"):
        return "call", target_of(insn), True
    if m == "TRAP":
        n = target_of(insn)
        return "call", rom_word(VECTOR_TOP - 32 * (n or 0)), True
    if m in ("JA", "JR"):                       # condition code UC
        if call_ret is not None:
            return "call", target_of(insn), False   # return point queued separately
        return "jump", target_of(insn), False
    if m.startswith(("JA", "JR", "DSJ")):       # conditional / loop
        return "cjump", target_of(insn), True
    return "op", None, True


class _Overlay:
    """Read view of base + local dicts, for trial exploration without copying."""
    __slots__ = ("base", "local")

    def __init__(self, base, local):
        self.base, self.local = base, local

    def __contains__(self, k):
        return k in self.local or k in self.base

    def __getitem__(self, k):
        return self.local[k] if k in self.local else self.base[k]


class Analysis:
    def __init__(self, table, rom_word):
        self.table = table
        self.rom_word = rom_word
        self.owner = {}                 # word addr -> start of instruction covering it
        self.code = {}                  # insn start -> Insn
        self.labels = {}                # addr -> 'sub' | 'loc' | 'ptr' | 'vec'
        self.xrefs = defaultdict(set)   # target -> {source addrs}
        self.callers = defaultdict(set)
        self.problems = []              # (addr, message)
        self.indirect = []              # addrs of JUMP/CALL/EXGPC via register
        self.jump_tables = []           # (jump insn addr, table addr)
        self.last_fail = None           # (addr, reason) of the last failed trial
        self.inline_callees = set()     # routines that read inline data after the call
        self.inline_sites = []          # (call insn addr, addr of inline data)
        self.return_points = []         # (GETPC addr, return address) of process-stack calls
        self._inline_cache = {}
        self.inline_skip = {}           # routine -> bits of inline data it skips before returning

    def explore(self, entries, commit=True, min_insns=0):
        """Follow flow from entries. Returns (ok, new_insns). With commit=False,
        any undecodable instruction or overlap (or fewer than min_insns new
        instructions) aborts and nothing is kept."""
        local = {}                      # ownership added by this call
        owner = _Overlay(self.owner, local)
        new = {}
        tables = []
        sites = []
        edges = []          # (kind, src, dst)
        stack = list(entries)
        while stack:
            pc = stack.pop()
            prev = None
            hist = []
            call_ret = None
            while True:
                if not in_rom(pc):
                    if not commit:
                        self.last_fail = (pc, "flow leaves ROM")
                        return False, None
                    self.problems.append((pc, "flow leaves ROM"))
                    break
                if pc in self.code or pc in new:
                    break
                if pc in owner:                      # middle of another insn
                    if not commit:
                        self.last_fail = (pc, f"lands inside insn at {owner[pc]:08X}")
                        return False, None
                    self.problems.append((pc, f"flow lands inside insn at {owner[pc]:08X}"))
                    break
                insn = self.table.get(pc)
                kind, tgt, falls = classify(insn, prev, self.rom_word, call_ret)
                if kind == "call" and tgt is not None and self.pops_return(tgt) is False and tgt in self.inline_skip:
                    falls = False       # callee returns past its inline argument
                    after = pc + insn.length + self.inline_skip[tgt]
                    edges.append(("retpt", pc, after))
                    stack.append(after)
                elif kind == "call" and tgt is not None and self.pops_return(tgt):
                    falls = False       # callee consumes inline data after the call
                    sites.append((pc, pc + insn.length))
                if kind == "bad":
                    if not commit:
                        self.last_fail = (pc, "undecodable word")
                        return False, None
                    self.problems.append((pc, "undecodable word on a code path"))
                    break
                span = range(pc, pc + insn.length, 16)
                if any(w in owner for w in span):
                    if not commit:
                        self.last_fail = (pc, "overlaps existing code")
                        return False, None
                    self.problems.append((pc, "instruction overlaps existing code"))
                    break
                for w in span:
                    local[w] = pc
                new[pc] = insn
                # SLL 5,Rn ; ADDI TABLE,Rn ; MOVE *Rn,Rn,1 ; JUMP Rn  -> jump table
                if insn.mnem == "JUMP" and kind == "ijump" and len(hist) >= 3:
                    reg = operands(insn)[0]
                    a, b, c = hist[-3:]
                    if (a.mnem == "SLL" and operands(a) == ["5h", reg]
                            and b.mnem == "ADDI" and operands(b)[1:] == [reg]
                            and c.mnem == "MOVE" and operands(c)[:2] == [f"*{reg}", reg]):
                        tables.append((pc, target_of_operand(operands(b)[0])))
                # GETPC Rn ; ADDI N,Rn  -> return address for a process-stack call
                if insn.mnem == "GETPC":
                    nxt = self.table.get(pc + insn.length)
                    reg = operands(insn)[0]
                    if nxt is not None and nxt.mnem == "ADDI" and operands(nxt)[1:] == [reg]:
                        n = target_of_operand(operands(nxt)[0])
                        if n is not None:
                            call_ret = pc + insn.length + n
                            # Some callees never return and the "return address" is
                            # really data, so this is only a candidate (trial-decoded).
                            self.return_points.append((pc, call_ret))
                if kind in ("call", "jump", "ret", "ijump", "icall"):
                    call_ret = None
                if kind in ("ijump", "icall"):
                    edges.append(("ind", pc, None))
                if tgt is not None:
                    edges.append((kind, pc, tgt))
                    if kind in ("call", "jump", "cjump"):
                        stack.append(tgt)
                if not falls:
                    break
                prev = insn
                hist = (hist + [insn])[-3:]
                pc += insn.length
        if not commit and len(new) < min_insns:
            self.last_fail = (None, f"only {len(new)} instructions")
            return False, None
        self.owner.update(local)
        self.code.update(new)
        self.jump_tables.extend(tables)
        self.inline_sites.extend(sites)
        self._record(edges)
        return True, new

    def pops_return(self, addr):
        """True if the routine pops its own return address and then uses it as
        a data pointer (inline table after the call site), so the call does not
        return there. Routines that pop it only to save it (sleep) or to jump
        back later count as normal returns."""
        if addr in self._inline_cache:
            return self._inline_cache[addr]
        result = False
        reg = None
        # The pop may follow a few setup instructions (e.g. a bounds check), as
        # long as nothing before it calls, returns or touches the stack.
        pc = addr
        for _ in range(6):
            insn = self.table.get(pc)
            if insn is None:
                break
            ops = operands(insn)
            if insn.mnem == "MMFM" and len(ops) == 2 and ops[0] == "SP" and "-" not in ops[1]:
                reg = ops[1]
                break
            if insn.mnem == "MOVE" and ops[:1] == ["*SP+"]:
                reg = ops[1]
                break
            if (insn.mnem in ("DW", "RETS", "RETI", "JUMP", "EXGPC", "CALL", "JA", "JR", "MMTM", "TRAP")
                    or any("SP" in o for o in ops)):   # CALLA/CALLR are balanced: look past them
                break
            pc += insn.length
        if reg:
            regs = {reg}                        # popped address and its copies
            pc += insn.length
            for _ in range(40):                 # linear look-ahead (calls and branches are passed over)
                i = self.table.get(pc)
                if i is None or i.mnem == "DW":
                    break
                o = operands(i)
                # ADDK/ADDI N,reg ; JUMP reg  -> returns past N bits of inline data
                if i.mnem in ("ADDK", "ADDI") and len(o) == 2 and o[1] in regs:
                    j = self.table.get(pc + i.length)
                    n = target_of_operand(o[0])
                    if j is not None and j.mnem == "JUMP" and operands(j) == [o[1]] and n is not None:
                        self.inline_skip[addr] = n
                        break
                if any(x in (f"*{r}", f"*{r}+") or x.startswith(f"*{r}(") for x in o for r in regs):
                    result = True
                    break
                if i.mnem in ("ADD", "SUB") and o[:1] and o[0] in regs:
                    result = True
                    break
                if i.mnem in ("ADDI", "ADDK", "SUBI", "SUBK") and len(o) == 2 and o[1] in regs:
                    pass                        # pointer arithmetic: still the inline address
                elif i.mnem == "MOVE" and len(o) == 2 and o[0] in regs and not o[1].startswith(("*", "@", "-")):
                    regs.add(o[1])              # MOVE reg,Rx: track the copy
                elif i.mnem in ("RETS", "RETI", "JUMP", "EXGPC") or any(r in o[1:] for r in regs):
                    break                       # flow leaves, or a tracked reg is overwritten
                pc += i.length
        self._inline_cache[addr] = result
        if result:
            self.inline_callees.add(addr)
        return result

    def _record(self, edges):
        for kind, src, dst in edges:
            if kind == "ind":
                self.indirect.append(src)
                continue
            self.xrefs[dst].add(src)
            if kind == "call":
                self.callers[dst].add(src)
                if self.labels.get(dst) != "vec":
                    self.labels[dst] = "sub"
            elif dst not in self.labels:
                self.labels[dst] = "loc"


def load_symbols(path):
    """ADDR NAME lines, plus structs. A struct with copies at fixed addresses
    gets one name per field and copy:

        struct player p1=10609A0 p2=1061550
        .C0 health        -> p1_health = 1060A60, p2_health = 1061610

    A struct reached through a register by convention (reg=A13: the current
    process) names its fields in comments: *A13(20h) -> ; A13.id. A field
    marked `long` (.80 xpos long) also names its high word: A8.xpos+10h.

    `ADDR NAME code` also makes ADDR a trusted code entry (code reached only
    through tables flow.py does not follow); `ADDR NAME data` keeps the
    pointer passes from decoding ADDR as code (data that decodes cleanly).

    Returns (absolute names, {register: {offset: field}}, code entries,
    {register: offsets of long fields}, data addresses).
    """
    syms, regs, entries, longs, data = {}, {}, [], {}, set()
    bases = fields = None
    with open(path) as f:
        for line in f:
            line = line.split("#", 1)[0].strip()
            if not line:
                continue
            w = line.split()
            if w[0] == "struct":
                kv = [p.split("=") for p in w[2:]]
                bases = [(k, int(v, 16)) for k, v in kv if k != "reg"]
                fields = None
                for k, v in kv:
                    if k == "reg":
                        fields = regs.setdefault(v.upper(), {})
                        lng = longs.setdefault(v.upper(), set())
            elif w[0].startswith("."):
                off = int(w[0][1:], 16)
                for prefix, base in bases:
                    syms[base + off] = f"{prefix}_{w[1]}"
                if fields is not None:
                    fields[off] = w[1]
                    if w[2:3] == ["long"]:
                        lng.add(off)
            else:
                bases, fields = [], None
                syms[int(w[0], 16)] = w[1]
                if w[2:3] == ["code"]:
                    entries.append(int(w[0], 16))
                elif w[2:3] == ["data"]:
                    data.add(int(w[0], 16))
    return syms, regs, entries, longs, data


def field_comment(text, regs, longs):
    """'; A8.xpos' for *A8(80h) / *A8 operands of a register with a struct."""
    out = []
    for r, off in re.findall(r"(?<!-)\*([AB]\d+)\b(?:\(([0-9A-F]+)h\))?(?!\+)", text):
        fields = regs.get(r, {})
        o = int(off, 16) if off else 0
        if o in fields:
            out.append(f"{r}.{fields[o]}")
        elif o - 0x10 in longs.get(r, ()):
            out.append(f"{r}.{fields[o - 0x10]}+10h")   # high word of a long field
    return f"    ; {', '.join(out)}" if out else ""


def label_name(a, kind, syms):
    if a in syms:
        return syms[a]
    return f"{kind}_{a:08X}"


def main():
    table_path, sym_path, out = sys.argv[1:4]
    table = load_table(table_path)
    syms, regs, sym_entries, longs, sym_data = load_symbols(sym_path)

    def rom_word(a):
        """32-bit little-endian value at bit address a, or None outside ROM."""
        if not (ROM_BASE <= a and a + 32 <= ROM_END):
            return None
        return _word(a) | (_word(a + 16) << 16)

    def _word(a):
        off = (a - ROM_BASE) // 8
        return ROM[off] | (ROM[off + 1] << 8)

    an = Analysis(table, rom_word)

    # 1. Vectors (traps 0..31). Trap 0 is reset.
    vec_entries = []
    for n in range(NUM_TRAPS):
        v = rom_word(VECTOR_TOP - 32 * n)
        if v is not None and in_rom(v):
            vec_entries.append(v)
            an.labels[v] = "vec"
            an.xrefs[v].add(VECTOR_TOP - 32 * n)
    an.explore(vec_entries)

    # Executed addresses from MAME traces (build/mame/pcs/*.pcs): known to be
    # code, so they are explored as trusted entries. Only addresses not already
    # reached get a trc_ label.
    def arg_files(flag):
        if flag not in sys.argv:
            return []
        out = []
        for path in sys.argv[sys.argv.index(flag) + 1:]:
            if path.startswith("--"):
                break
            out.append(path)
        return out

    # Observed targets of register jumps (SITE TARGET COUNT lines).
    # tools/jumps_read.txt (read by hand): SITE TARGET..., SITE - (never taken),
    # SITE ret (returns through a saved address).
    jump_targets = defaultdict(set)
    jumps_never, jumps_ret = set(), set()
    for path in arg_files("--jumps"):
        for line in open(path):
            w = line.split("#", 1)[0].split()
            if len(w) < 2:
                continue
            site = int(w[0], 16)
            if w[1] == "-":
                jumps_never.add(site)
            elif w[1] == "ret":
                jumps_ret.add(site)
            elif len(w) == 3 and len(w[2]) < 8:
                jump_targets[site].add(int(w[1], 16))   # a run's SITE TARGET COUNT
            else:
                jump_targets[site] |= {int(t, 16) for t in w[1:]}

    if "--entries" in sys.argv:
        pcs = set()
        for path in sys.argv[sys.argv.index("--entries") + 1:]:
            if path.startswith("--"):
                break
            for line in open(path):
                line = line.split("#", 1)[0].strip()
                if line:
                    pcs.add(int(line, 16))
        for v in sorted(pcs):
            if v not in an.code and in_rom(v):
                an.labels.setdefault(v, "trc")
                an.explore([v])
    # Code entries named in the symbol file.
    for v in sym_entries:
        if v not in an.code and in_rom(v):
            an.labels.setdefault(v, "sym")
            an.explore([v])
    strong = len(an.code)

    vec_area = VECTOR_TOP - 32 * NUM_TRAPS
    tried = set()
    failed = set()                  # retried on the next outer pass
    found = defaultdict(int)        # kind -> entries accepted

    def try_entry(v, src, kind, min_insns=0):
        if v in tried or v in an.code or not in_rom(v) or v >= vec_area or v in sym_data:
            return False
        tried.add(v)
        ok, _ = an.explore([v], commit=False, min_insns=min_insns)
        if not ok:
            failed.add(v)
        if ok:
            found[kind] += 1
            an.labels.setdefault(v, kind)
            an.xrefs[v].add(src)
        return ok

    def pointer_passes():
        """2. Jump tables and MOVI immediates, repeated until nothing new."""
        done_tables = set()
        while True:
            before = len(an.code)
            for jaddr, t in list(an.jump_tables) + list(an.inline_sites):
                if t in done_tables or t is None:
                    continue
                done_tables.add(t)
                limit = 256
                first = rom_word(t)
                if first is not None and (first & 0xFFFF) < 64 and in_rom(rom_word(t + 16) or 0):
                    limit = first & 0xFFFF      # 16-bit count, then that many pointers
                    t += 16
                for i in range(limit):
                    v = rom_word(t + 32 * i)
                    if v is None or not in_rom(v) or (t + 32 * i) in an.owner:
                        break
                    if v in an.code:
                        an.xrefs[v].add(jaddr)
                        an.labels.setdefault(v, "tbl")
                        continue
                    if not try_entry(v, jaddr, "tbl"):
                        break
            for src, v in list(an.return_points):
                if v not in an.code and try_entry(v, src, "loc"):
                    an.labels[v] = "loc"
            for insn in list(an.code.values()):
                if insn.mnem == "MOVI":
                    v = target_of_operand(operands(insn)[0])
                    if v is not None:
                        try_entry(v, insn.addr, "ptr")
            if len(an.code) == before:
                return

    pointer_passes()
    after_ptrs = len(an.code)

    # 3. Pointers stored in data: any 32-bit value in a non-code part of ROM
    #    that points into ROM, accepted only if at least 4 instructions decode
    #    cleanly to a proper end (random data almost never does).
    def has_code_sibling(a):
        """True if a neighbouring entry of a pointer table (same record size,
        either side) points to known code: short targets are then trusted."""
        for stride in (32, 48, 64, 96, 128):
            for n in (a - stride, a + stride):
                w = rom_word(n) if n not in an.owner else None
                if w is not None and w in an.code:
                    return True
        return False

    while True:
        before = len(an.code)
        tried -= failed
        failed.clear()
        a = ROM_BASE
        while a < vec_area:
            if a not in an.owner and (a + 16) not in an.owner:
                v = rom_word(a)
                if v is not None and ROM_BASE <= v < vec_area and v % 16 == 0:
                    try_entry(v, a, "dptr", min_insns=1 if has_code_sibling(a) else 4)
            a += 16
        pointer_passes()
        if len(an.code) == before:
            break

    # --why ADDR: explain why ADDR was not accepted as code.
    if "--why" in sys.argv:
        v = int(sys.argv[sys.argv.index("--why") + 1], 16)
        if v in an.code:
            print(f"{v:08X} is code")
        else:
            ok, new = an.explore([v], commit=False)
            fa, why = an.last_fail if not ok else (None, "decodes cleanly now")
            print(f"{v:08X}: {why}" + (f" at {fa:08X}" if fa is not None else ""))
        return

    # 4. Output.
    code_words = len(an.owner)
    total_words = (ROM_END - ROM_BASE) // 16
    # Static reading of unobserved register jumps (report and comments only;
    # exploration already stopped at them).
    def straight_before(a, n=40):
        """Instructions before a in straight-line order, nearest first."""
        out, pc = [], a
        while len(out) < n:
            prev = next((pc - 16 * k for k in range(1, 4)
                         if pc - 16 * k in an.code and pc - 16 * k + an.code[pc - 16 * k].length == pc), None)
            if prev is None or an.code[prev].mnem in ("RETS", "RETI", "RETM", "JUMP", "EXGPC", "JA", "JR", "JRUC", "JAUC"):
                break                           # does not fall through into pc
            out.append(prev)
            pc = prev
        return out

    def writes(insn, reg):
        ops = operands(insn)
        if insn.mnem in ("MMFM",):
            return reg in ops[1:] or any("-" in o and o[0] == reg[0] and
                                         int(o.split("-")[0][1:]) <= int(reg[1:]) <= int(o.split("-")[1][1:])
                                         for o in ops[1:])
        return len(ops) >= 2 and ops[-1] == reg or (len(ops) >= 2 and ops[1] == reg and not ops[1].startswith("*"))

    link_returns, table_jumps = set(), {}
    for site in set(an.indirect) - set(jump_targets):
        insn = an.code[site]
        reg = operands(insn)[0]
        before = straight_before(site)
        for b in before:
            i = an.code[b]
            if writes(i, reg):
                ops = operands(i)
                if (i.mnem == "MMFM" and ops[0] in ("SP", "A12")) or (i.mnem == "MOVE" and ops[0] in ("*SP+", "*A12+")):
                    link_returns.add(site)      # its return address, popped earlier
                elif i.mnem == "MOVE" and ops[:2] == [f"*{reg}", reg] and len(before) > before.index(b) + 1:
                    j = an.code[before[before.index(b) + 1]]
                    jo = operands(j)
                    t = target_of_operand(jo[0]) if j.mnem == "ADDI" and jo[1:] == [reg] else None
                    if t is not None:           # ADDI table,Rn ; MOVE *Rn,Rn,1 ; JUMP Rn
                        k, got = 0, []
                        while k < 64 and rom_word(t + 32 * k) in an.code:
                            got.append(rom_word(t + 32 * k))
                            k += 1
                        if got:
                            table_jumps[site] = (t, got)
                break
    # The diagnostics call without a stack: MOVI routine,Bn; EXGPC Bn leaves the return
    # address in Bn, and the routine returns with EXGPC Bn. An EXGPC Bn whose register
    # its straight-line code never wrote is such a return, and so is one whose Bn was
    # last set by MOVE Rx,Bn after the routine saved it (MOVE Bn,Rx, up to 100 words
    # before) to make calls of its own.
    def saved_before(a, reg, src):
        return any(an.code.get(a - 16 * k) is not None and an.code[a - 16 * k].mnem == "MOVE"
                   and operands(an.code[a - 16 * k])[:2] == [reg, src] for k in range(1, 100))

    b_returns = set()
    for site in set(an.indirect) - set(jump_targets) - link_returns:
        insn = an.code[site]
        reg = operands(insn)[0]
        if insn.mnem != "EXGPC" or reg[0] != "B":
            continue
        w = next((b for b in straight_before(site) if writes(an.code[b], reg)), None)
        if w is None:
            b_returns.add(site)
        elif an.code[w].mnem == "MOVE" and len(operands(an.code[w])) == 2 and \
                saved_before(w, reg, operands(an.code[w])[0]):
            b_returns.add(site)
    link_returns |= b_returns | (jumps_ret & set(an.indirect))
    for site, (t, got) in table_jumps.items():
        jump_targets[site] = set(got)
    for site, targets in jump_targets.items():
        insn = an.code.get(site)
        if insn and insn.text.split()[0] in ("JUMP", "CALL"):
            for t in targets:
                if t in an.code:
                    an.labels.setdefault(t, "loc")
                    an.xrefs[t].add(site)
    # A process-stack call (GETPC Rn ; ADDI N,Rn ; MOVE Rn,-*A12 ; JA x) returns to
    # GETPC + N: that is a continuation of the caller, not a function, even when a
    # trace reached it before the pointer passes could label it.
    for src, v in an.return_points:
        if an.labels.get(v) == "trc" and v in an.code and not an.callers.get(v):
            an.labels[v] = "loc"
            an.xrefs[v].add(src)
    names = {a: label_name(a, k, syms) for a, k in an.labels.items()}

    def sym_text(text):
        def rep(m):
            v = int(m.group(1), 16)
            return names.get(v) or syms.get(v) or m.group(0)
        return re.sub(r"\b([0-9A-F]{6,8})h\b", rep, text)

    def jump_comment(a):
        t = sorted(jump_targets.get(a, ()))
        if a in jumps_never:
            return "    ; never taken (tools/jumps_read.txt)"
        if not t:
            return ""
        shown = ", ".join(names.get(x) or f"{x:08X}" for x in t[:4])
        tab = f"table {table_jumps[a][0]:08X}: " if a in table_jumps else ""
        return f"    ; -> {tab}{shown}" + (f" (+{len(t) - 4})" if len(t) > 4 else "")

    with open(out + ".asm", "w") as f:
        f.write("; UMK3 arcade rev L1.2 - code-following disassembly (tools/flow.py)\n")
        f.write("; TMS34010 bit addresses. Data shown as DW (16-bit words).\n\n")
        a = ROM_BASE
        data_run = []

        def flush():
            for i in range(0, len(data_run), 8):
                row = data_run[i:i + 8]
                f.write(f"{row[0][0]:08X}:   DW " + ",".join(f"{w:04X}h" for _, w in row) + "\n")
            data_run.clear()

        while a < ROM_END:
            if a in an.code:
                flush()
                if a in an.labels:
                    refs = sorted(an.xrefs.get(a, ()))
                    shown = ", ".join(f"{r:08X}" for r in refs[:6]) + (" ..." if len(refs) > 6 else "")
                    f.write(f"\n{names[a]}:" + (f"    ; refs: {shown}" if refs else "") + "\n")
                insn = an.code[a]
                f.write(f"{a:08X}:   {sym_text(insn.text)}{field_comment(insn.text, regs, longs)}{jump_comment(a)}\n")
                a += insn.length
            else:
                data_run.append((a, _word(a)))
                a += 16
        flush()

    with open(out + ".funcs", "w") as f:
        f.write("addr\tkind\tname\tcallers\n")
        for a in sorted(an.labels):
            k = an.labels[a]
            if k in ("sub", "vec", "ptr", "tbl", "dptr", "trc", "sym") and a in an.code:
                f.write(f"{a:08X}\t{k}\t{names[a]}\t{len(an.callers.get(a, ()))}\n")

    kinds = defaultdict(int)
    for a, k in an.labels.items():
        if a in an.code:
            kinds[k] += 1
    print(f"instructions:      {len(an.code)}")
    print(f"  from vectors (+traces):  {strong}  ({kinds['trc']} trace entries)")
    print(f"  + jump tables, MOVI:     {after_ptrs - strong}  ({found['tbl']} table entries, {found['ptr']} MOVI pointers)")
    print(f"  + pointers found in data:{len(an.code) - after_ptrs}  ({found['dptr']} entries, lower confidence)")
    print(f"code coverage:     {code_words}/{total_words} words = {100 * code_words / total_words:.1f}% of ROM")
    print(f"jump tables:       {len(set(t for _, t in an.jump_tables))}")
    print(f"labels:            {kinds['vec']} vec, {kinds['sub']} sub, {kinds['tbl']} tbl, {kinds['ptr']} ptr, {kinds['dptr']} dptr, {kinds['loc']} loc")
    print(f"inline-data calls: {len(an.inline_sites)} call sites to {len(an.inline_callees)} routines: " + ", ".join(f"{a:08X}" for a in sorted(an.inline_callees)))
    print(f"inline-arg skips:  " + ", ".join(f"{a:08X} (+{n} bits)" for a, n in sorted(an.inline_skip.items())))
    ind = set(an.indirect) - link_returns
    seen = ind & (set(jump_targets) | jumps_never)
    with open(out + ".indirect", "w") as f:
        f.write("# register jumps with no observed target (umk3 run --jumps); 6 instructions before each\n")
        for a in sorted(ind - seen):
            ctx, pc = [], a
            for back in range(2, 0x200, 1):
                b = a - 16 * back
                if b in an.code and b + an.code[b].length <= a and b not in ctx:
                    if not ctx or b + an.code[b].length == ctx[0]:
                        ctx.insert(0, b)
                    if len(ctx) == 6:
                        break
            f.write(f"== {a:08X}\n")
            for b in ctx + [a]:
                f.write(f"  {b:08X}: {sym_text(an.code[b].text)}\n")
    print(f"indirect transfers {len(ind) + len(link_returns)} (JUMP/CALL/EXGPC via register): "
          f"{len(link_returns)} return through a popped return address ({len(b_returns)} a B-register link), {len(seen)} with targets "
          f"observed in --jumps runs or read by hand ({len(table_jumps)} read from a ROM table), {len(ind) - len(seen)} unknown")
    print(f"problems:          {len(an.problems)} (see {out}.problems)")
    with open(out + ".problems", "w") as f:
        for a, msg in sorted(an.problems):
            f.write(f"{a:08X}\t{msg}\n")


if __name__ == "__main__":
    ROM = open(sys.argv[4], "rb").read()
    main()
