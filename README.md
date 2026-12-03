# UMK3-Arcade-Decomp

Reverse-engineering the arcade **Ultimate Mortal Kombat 3, rev L1.2** (Midway Wolf unit,
TMS34010 CPU): the revision Fightcade players use.

No ROM data lives here. `make` reads your own `umk3.zip` (default: Fightcade's FBNeo copy,
override with `make ZIP=/path/umk3.zip`) and writes everything into `build/`.

## Layout
- `tools/prep_rom.py`: checks u54/u63 against MAME's SHA1s, interleaves them into the
  1 MiB program image `build/umk3_l12_prog.bin`, and prints the interrupt vectors.
- `tools/dasm/`: standalone build of MAME's TMS34010 disassembler (`mame/`, BSD-3-Clause,
  Zsolt Vasvari) with a small stub `emu.h` and a command-line driver.
- `ref/`: MAME's Wolf-unit driver sources (`midwunit*`) for the memory map. Not committed.

- `tools/flow.py`: code-following disassembler (see below).
- `tools/coverage.py`: how much of the ROM is code, and which unreached regions still
  decode like code.
- `tools/mame_trace.sh`, `tools/trace/pcset.cpp`, `tools/trace_compare.py`: MAME
  tracing to confirm the analysis (see below).
- `rust/tms34010/`: TMS34010 interpreter in Rust, ported from MAME's core (see below).
- `rust/umk3/`: the Wolf-unit board as the CPU sees it, plus `run` and `compare` commands.
- `tools/cpu_compare.sh`: checks the interpreter against MAME, instruction by instruction.
- `symbols.txt`: hand-maintained names for addresses. Add to it as you learn things.

## Usage
    make                                   # everything below
    make coverage                          # coverage report
    build/tms34010-dasm build/umk3_l12_prog.bin FF8178E0 FF817C00   # raw range
    python3 -I tools/flow.py build/umk3_l12.table.tsv symbols.txt build/umk3_l12.flow \
        build/umk3_l12_prog.bin --why FFADE410   # why isn't this address code?

Outputs in `build/`:
- `umk3_l12.flow.asm`: **the main listing.** Code with labels, xref comments and
  symbol names; everything else as `DW` rows.
- `umk3_l12.flow.funcs`: every routine/entry point, how it was found, caller count.
- `umk3_l12.flow.problems`: code paths that ran into undecodable words (should be empty).
- `umk3_l12.asm`: the old linear sweep, kept for comparison.

## How flow.py finds code
Entry points, from most to least confident (label prefix in brackets):
1. The 32 trap vectors (`vec_`), then every call/jump target (`sub_`, `loc_`).
2. Jump tables, `SLL 5,Rn; ADDI TABLE,Rn; MOVE *Rn,Rn; JUMP Rn` (`tbl_`), and code
   addresses in `MOVI` immediates (`ptr_`).
3. Any 32-bit value in non-code ROM that points into ROM (`dptr_`), kept only if it
   decodes as at least 4 instructions with no invalid words. About 43% of random words
   are invalid opcodes, so data rarely passes; still, treat these as lower confidence.

Midway calling conventions it understands (besides `CALLA`/`CALLR` ... `RETS`):
- **Process-stack call:** `GETPC A7; ADDI n,A7; MOVE A7,-*A12; JA target`, returning with
  `MMFM A12,A7; EXGPC A7`. A12 is a per-process stack that survives sleeps.
- **Link-register call:** `MOVI target,B6; EXGPC B6` (also B5), return with `EXGPC B6`.
- **Inline data after a call:** routines that pop their own return address and read
  through it. Three forms so far: random pick from `n` inline longs, a count-prefixed
  list of code pointers, and an inline jump table. Their callers don't fall through,
  and inline code pointers are followed.
- **Inline argument skip:** `FFB3A240` reads a 16-bit inline word and returns past it.
- **Two-way inline branch:** `FFB397C0` (and `FFB397A0`, which calls something first)
  is followed by two code pointers and jumps through one of them.
- Process-stack calls don't always return: sometimes the "return address" is really a
  data pointer for the callee. Return points are therefore only trial-decoded.
- Pointer tables with tiny handlers (e.g. 48-bit records at `FF819430`: a 16-bit value
  plus a code pointer) are accepted when a neighbouring entry already points to code.

Current result: ~52.9k instructions, 19.5% of the ROM as code, with no problems. Against
MAME traces of attract mode and a 142-second match, the static analysis alone explains
99.8% of executed addresses, and none land inside a misdecoded instruction. The other ~78% decodes like data (animation scripts, image headers, tables),
which is plausible for MK.

## Addresses
TMS34010 addresses are **bit** addresses. Program ROM is `FF800000`-`FFFFFFFF`, so
byte offset in the image = `(addr - FF800000) / 8`. Key map (MAME `midwunit.cpp`):

| Range (bit addr)      | What |
|-----------------------|------|
| `00000000-003FFFFF`   | VRAM |
| `01000000-013FFFFF`   | main RAM |
| `01400000-0145FFFF`   | CMOS (NVRAM) |
| `01600000-0160001F`   | security PIC |
| `01680000-0168001F`   | sound board (DCS) |
| `01800000-0187FFFF`   | I/O |
| `01880000-018FFFFF`   | palette |
| `01A00000-01A000FF`   | blitter DMA |
| `01B00000-01B0001F`   | video control |
| `02000000-06FFFFFF`   | graphics ROMs |
| `FF800000-FFFFFFFF`   | program ROM |

## Landmarks
- Reset vector: `FF8178E0` (DINT, SP = `010FFFF0`, hardware init, then `JA FFBA5BB0`).
- Other vectors: 1 → `FF8045D0`, 2 → `FF81F0F0`, 10 → `FF81DDB0`, rest → `FF81F110`.
- RAM from Fightcade's training-mode script: P1 health `01060A60`, P2 health `01061610`,
  P1 facing `01030541`, P2 facing `0105FA01`, combo counter = [`010615C0`/`01060A10`] + `390`.

## Confirming coverage with MAME traces
Needs MAME (tested with 0.276; `apt install mame` on Debian). Tracing runs at about 10%
speed, far too slow to play, so it works in two steps: you play at full speed while
MAME records only the inputs, then the recording is replayed headless with the debugger
tracing every instruction. The trace streams through `build/pcset`, which keeps only
the unique executed addresses (a full trace is ~125 MB per emulated second).

    make tracetools
    tools/mame_trace.sh attract 60         # optional: attract mode, no input needed
    tools/mame_trace.sh record match1      # play; Esc to quit. Saves build/mame/inp/match1.inp
    tools/mame_trace.sh trace match1       # unattended replay, ~8x the recording's length
    make                                   # main listing now includes traced code
    make tracecheck                        # how well does static analysis alone do?

Every executed address in `build/mame/pcs/*.pcs` is fed to flow.py as trusted code, so
`umk3_l12.flow.asm` covers everything that has been seen running (new labels: `trc_`).
`make tracecheck` instead compares the traces with `umk3_l12.static.asm`, a listing
built without them, and reports what the static analysis missed and any executed
address that lands *inside* one of its instructions (a decoding mistake). Every run
starts from factory CMOS settings so that replays match their recordings. Point
`ROMPATH` at another folder if your `umk3.zip` isn't in Fightcade's.

To cover as much code as possible, record varied sessions: every character, specials,
fatalities and other finishers, the tower, and the menus.

## Rust interpreter
The first step toward a native port: an interpreter that behaves exactly like MAME's
TMS34010, so later stages (a static recompiler, then hand-rewritten code) have a
reference to check against.

- `rust/tms34010`: no dependencies. A port of MAME's core, keeping its exact
  memory-access patterns for field reads and writes. `optable.rs` is generated from
  MAME's opcode table by `tools/gen_optable.py` (`tools/tms34010_optable.txt`).
  FILL and PIXBLT B are ported, also through VRAM shift-register transfers;
  LINE and the other PIXBLTs stop with `Fault::Unimplemented`.
- `rust/umk3`: RAM, ROM, CMOS, palette, inputs and DIP switches (MAME defaults),
  VRAM in MAME's layout (pixel + palette byte per entry), video control register,
  blitter registers, shift-register row copies, and the graphics ROMs. Not emulated
  yet: blitter drawing and timing, sound board (DCS), security PIC.

```sh
make interp                       # cargo build --release
target/release/umk3 run build/umk3_l12_prog.bin 2000000
make cpucompare MAX=20000000      # lockstep against MAME
```

`make cpucompare` also builds `build/umk3_l12_gfx.bin` (graphics ROMs,
`tools/prep_gfx.py`) and, on first use, `build/mame/cmos.bin`: factory-settings
CMOS saved from one MAME boot. Both sides start from it; with an empty CMOS the
game stops on "ERRORS DETECTED -- ANY BUTTON TO CONTINUE" and never reaches
attract mode.

`cpucompare` runs MAME with a trace that logs PC, ST and all 31 registers before
every instruction, and feeds it through a FIFO to `umk3 compare`, which:
- injects an interrupt wherever MAME took one (if that follows a hardware read,
  MAME's registers are taken first, and its ST is accepted after that RETI);
- after an instruction that touched hardware not emulated yet, takes the registers
  from MAME ("hw sync") and counts the site;
- follows MAME through FILL/PIXBLT instructions that span several timeslices;
- otherwise stops at the first difference, showing the last 32 instructions.

MAME traces at about 55k instructions a second, so 20M instructions take ~6 minutes.

Status: 150M instructions (boot into attract mode, 165K interrupts) match MAME.
About 351K hw syncs remain, mostly blitter-busy polls, CPU timing counters (our
cycle count does not yet match MAME's) and sound/PIC status.

## Next steps
1. Name things: start from `p1_health`/`p2_health` users and `process_sleep` callers.
2. Map the process system (dispatcher near `FF969930`, process struct layout via A13).
3. Resolve the remaining ~160 indirect jumps; check the few unreached code-like regions
   (`make coverage`).
4. Record more MAME sessions (above) until traces stop finding missed code.

## License
MIT (see `LICENSE`), except `tools/dasm/mame/` and `rust/tms34010/` (with
`tools/tms34010_optable.txt`), which are MAME code or derived from it, under
BSD-3-Clause (see `tools/dasm/mame/LICENSE` and `rust/tms34010/LICENSE`). Mortal Kombat is a trademark of its owners; this
repository contains no game code or data, and you need your own ROM set.
