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
  memory-access patterns for field reads and writes and its cycle counts.
  `optable.rs` is generated from MAME's opcode table by `tools/gen_optable.py`
  (`tools/tms34010_optable.txt`). FILL and PIXBLT B are ported, also through VRAM
  shift-register transfers; LINE and the other PIXBLTs stop with
  `Fault::Unimplemented`. `video.rs` is MAME's scanline timer: VCOUNT, the display
  interrupt, DPYADR, and HCOUNT, all in CPU cycles against the screen's pixel clock.
- `rust/adsp2100`: no dependencies. A port of MAME's ADSP-21xx core (ADSP-2101/2105
  paths), the DCS sound CPU, including MAME's integer wraparound in the multiplier
  and its slice behaviour (interrupts checked when a slice starts; a jump to itself
  or IDLE ends the slice).
- `rust/umk3`: the Wolf-unit board. RAM, ROM, CMOS, palette, inputs and DIP switches
  (MAME defaults), VRAM in MAME's layout (pixel + palette byte per entry), video
  control register, the DMA blitter (`blitter.rs`, drawing and busy/IRQ timing),
  graphics ROMs, and MAME's UMK3 palette-queue slowdown (100 cycles per write to
  `0106A060-0106A09F`, `init_umk3`). `dcs.rs` is the DCS 8K sound board (MAME
  `dcs_audio_8k_device`): the ADSP-2105 at 10 MHz running the sound ROMs, banked
  ROM, latches, the internal timer, and MAME's high-level SPORT1 autobuffer that
  copies half-buffers to the DAC (31.25 kHz) and raises IRQ1. It catches up to the
  main CPU whenever the main CPU touches it and once a frame. `hle.rs` stands in for
  the security PIC (MAME's serial-number simulation, game 528) and, when no sound
  ROMs are loaded, for the DCS latches (`03E7` answers `0002`).

```sh
make interp                       # cargo build --release
make build/umk3_snd.bin           # sound ROMs (tools/prep_snd.py)
target/release/umk3 run build/umk3_l12_prog.bin 200000000 \
    --cmos build/mame/cmos.bin --gfx build/umk3_l12_gfx.bin --snap /tmp/frames --every 60 \
    --snd build/umk3_snd.bin --wav /tmp/umk3.wav
make cpucompare MAX=20000000      # lockstep against MAME
```

`run` boots the game on its own (about 15x real time, 5-6x with sound) into attract
mode; with `--snap` it writes every Nth frame as a PPM, scanned out the way MAME's
`midtunit_video_device::scanline_update` does, and with `--snd`/`--wav` the sound.

Sound check: MAME's `-wavwrite` output (at `-samplerate 31250`) is our DAC stream
through a 7-tap smoothing filter (weights about .28/.46/.28) to within 1 LSB on
average, over the attract music. Our music starts 0.15 s earlier than MAME's,
because the main CPU's boot timing differs in the PIC/DCS handshakes (above), and
in gameplay sound effects can land up to half a frame off against the music for the
same reason.

### Playing
`make play` (or `umk3 play PROG --gfx GFX --snd SND [--cmos CMOS]`) opens a window
at 2x scale with sound (cpal, the default output device) and runs at the real
54.7 Hz (Tab fast-forwards, `--fast` always).

| | move | HP | BL | HK | LP | RN | LK | coin | start |
|---|---|---|---|---|---|---|---|---|---|
| P1 | arrows | Q | W | E | A | S | D | 5 | 1 |
| P2 | I J K L | U | O | P | 7 | 8 | 9 | 6 | 2 |

F2 is the test button, F3 a service coin, Esc quits. The factory settings need
two credits to start.

CMOS (credits, settings, audits, high scores) persists: `--nvram F` loads it from F
if F exists (otherwise from `--cmos`) and writes it back, in MAME's nvram format,
every few seconds when it changed and at exit (`run` writes it at the end). `make
play` keeps it in `build/play_cmos.bin`, starting from the factory image; delete
that file to reset. Checked against MAME: two coins, save, reboot, START reaches
mode select with two credits on both, and the saved CMOS bytes match MAME's.

Inputs are sampled once a frame, once it has been scanned out. `play --record F`
writes them as an input script, one line per change (`FRAME IN0 IN1 IN2`, see
`rust/umk3/src/input.rs`). `run --inputs F`, `play --inputs F` and
`compare --inputs F` replay one exactly, and `INPUTS=F tools/cpu_compare.sh` feeds
the same script to MAME (through Lua, setting the port fields at the same frame), so
gameplay is checked in lockstep too, not only attract mode.

`make cpucompare` also builds `build/umk3_l12_gfx.bin` (graphics ROMs,
`tools/prep_gfx.py`) and, on first use, `build/mame/cmos.bin`: factory-settings
CMOS saved from one MAME boot. Both sides start from it; with an empty CMOS the
game stops on "ERRORS DETECTED -- ANY BUTTON TO CONTINUE" and never reaches
attract mode.

`cpucompare` runs MAME with a trace that logs PC, ST, all 31 registers and the
total cycle count before every instruction, and feeds it through a FIFO to
`umk3 compare`, which:
- checks our cycle count against MAME's before every instruction (reports sites);
- takes interrupts from our own timers (display interrupt, blitter done), and
  reports any MAME took that we did not;
- after an instruction that touched hardware not emulated exactly (PIC, DCS), takes
  the registers from MAME ("hw sync") and counts the site; an interrupt right after
  such an instruction takes MAME's registers first, and its ST after that RETI;
- follows MAME through FILL/PIXBLT instructions that span several timeslices;
- otherwise stops at the first difference, showing the last 32 instructions.

To check the picture too, let both sides save frames and diff them:

```sh
SNAP=/tmp/fd EVERY=30 SECONDS_TO_RUN=50 tools/cpu_compare.sh 400000000
tools/frame_diff.sh /tmp/fd 30     # differing frames -> /tmp/fd/diff/K.png
```

Status: 20M instructions match MAME cycle for cycle with every interrupt
generated by us; the only hw syncs left (15.4K at 6 sites) are PIC and DCS
handshakes, whose timing depends on chips we do not emulate (MAME runs the real
PIC16C57 program and the ADSP-2105 sound CPU). With `INPUTS=tools/inputs/coin_start.txt` a scripted
session (two coins, start, mode and fighter select, into a fight) matched for
120M instructions, with every saved frame identical. `UMK3_SYNCLOG=N` prints the
first N syncs with the registers that differed.

## Next steps
1. Name things: start from `p1_health`/`p2_health` users and `process_sleep` callers.
2. Map the process system (dispatcher near `FF969930`, process struct layout via A13).
3. Resolve the remaining ~160 indirect jumps; check the few unreached code-like regions
   (`make coverage`).
4. Record more MAME sessions (above) until traces stop finding missed code.

## License
MIT (see `LICENSE`), except `tools/dasm/mame/`, `rust/tms34010/` (with
`tools/tms34010_optable.txt`) and `rust/adsp2100/`, which are MAME code or derived
from it, under BSD-3-Clause (see `tools/dasm/mame/LICENSE`, `rust/tms34010/LICENSE`
and `rust/adsp2100/LICENSE`). Mortal Kombat is a trademark of its owners; this
repository contains no game code or data, and you need your own ROM set.
