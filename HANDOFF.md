# Handoff: UMK3 decomp + Wolf-unit emulator

Commit and push only when asked. Never commit ROM-derived data (build/ is ignored).

## Start here (state after session 82, 2026-12-06; session 82 pushed 1a10a9d)
- Decomp: all functions have names, counted as flow.funcs names not of the
  form prefix_XXXXXXXX:
  awk -F'\t' 'NR>1 && $3 !~ /^[a-z]+_[0-9A-F]{8}$/' build/umk3_l12.flow.funcs | wc -l
  (names and notes in symbols.txt). Listing: `make all` -> build/umk3_l12.flow.asm.
  Executed by some run: 51016 of 53761 listed instructions
  (tools/unexecuted.py; traces in build/pcs from `make pcs`, `make specials`,
  `make finishers`, `make treasures`, `make kodes`, `make cpuvs`, `make
  random`, `make kombo_runs`). tools/table_runs.py lists pointer tables / switch_inline cases
  no run reached.
  Register jumps: 0 unknown (tools/jumps_read.txt). `ADDR NAME data` in
  symbols.txt keeps flow.py from decoding data as code. Dead code: unref_*
  (tools/dead_refs.py finds never-run functions called only from unref_ code).
- Tools: `umk3 run` with --watch (RAM or CMOS) / --at (prints a0 a8 a10 a13
  a3 a11 a14) / --poke (RAM or CMOS) / --dsw HEX (DIP word) / --procs / --pcs
  / --jumps / --snap (the directory must exist), --bot [--tower N]; input
  scripts in tools/inputs (moves/ via tools/move_script.py), random games
  (tools/random_play.py --boss N --skill N), CMOS adjustments
  (tools/cmos_adj.py), kombo strings (tools/kombos.py, make kombos).
  Useful pokes: p1_char 1060A30, p2_char 10615E0 (@2381 for the CPU's
  fighter), healths 1060A60 / 1061610, cpu_skill 1062270, random_seed
  105B950/960, kode unlocks 10621E0/10621F0/1062200.
- Checks after any change that adds labels or touches the emulator:
  `make recomp`, then 60M with `--cmos build/mame/cmos.bin --gfx --snd --pic`
  recompiled and interpreted must give `PC=FF805C80 cycles=171054732
  blits=84407` (without --cmos the numbers differ), and `umk3 abcheck ...
  130000000 ... --inputs tools/inputs/two_player_normals.txt` must say
  identical (97.8% recompiled).
- Next, in order of value:
  1. Unexecuted code by function (tools/unexecuted.py $(find build -name
     '*.pcs' -not -path '*/tmp/*') ranks them):
     situational branches of moves (near a wall, blocked, missed: make
     specials_blocked, moves/jax_gotcha_wall show the way), menu_cursor_proc,
     text formatter branches no string uses, CPU answers still gated (a
     cornered CPU, boss skill paths). Mostly done: coin / credit / pricing
     (session 81), switch_inline cases (tools/table_runs.py --switches).
     Not reachable: RAM-test failure paths, crumble_kahn_anim, the cases
     listed in session 81. More random play adds almost nothing (session
     82: 32 runs, +4): only targeted scripts still pay.
  2. Weak names and comments ending in "..." (~200 lines).
  3. Kombo strings: done (session 82: make kombo_runs plays all 89, the
     step window and the input gotcha are in session 82; P2 checked once).
  4. Pointer tables: all entries run except react_liukang_lk_hold (can
     never run, session 81), block_react_10 (in no attack list) and
     anim_cmd_flip_y (tools/table_runs.py TABLE COUNT).
- Gotchas: in input scripts a button released for one frame is not seen as
  released (release 2+ frames between presses; session 82); --watch takes absolute addresses only; bot runs play differently
  under --recomp and the interpreter, and all their rounds end on time;
  /tmp is small, use build/tmp; shell heredocs holding Makefile `$$(...)`
  text get blocked by the safety check: edit the Makefile with the editor.
  In the attract demo the fighters' processes are elsewhere (0106D1A0,
  0106D890, 0106A800; action at +1F0h, attack at +350h).

# History

## Static recompiler (started 2026-12-04)

## Goal (agreed with the user)
A **cycle-exact** recompiler for the main TMS34010 code: the same cycles,
interrupts and timeslice behaviour as the interpreter, checked against MAME
with `compare`. The aim is a trustworthy base for later hand-rewriting; the
speedup is secondary. Generated code is derived from the ROM, so it stays in
`build/` (gitignored). Only the generator is committed.

## Done this session
1. **Interpreter split into per-op methods.** This is `rust/tms34010/src/ops.rs`,
   generated once by a script from the old `execute` match and now
   hand-maintained.
   - There are 94 `pub fn x_*(&mut self, bus, kind: Op, b: bool, op: u16)` methods,
     all `#[inline(always)]`. The conditional and absolute jumps are
     `x_jcc(bus, kind, op)`, in `lib.rs`; this was renamed from `jump` because
     it clashed with `JUMP Rs` → `x_jump`.
   - `execute` is now a dispatch table. Interpreter speed is unchanged
     (60M instructions with sound and PIC: 5.04 s).
   - New public helpers in `lib.rs`:
     - `Cpu::decode(op)` and `Cpu::method_name(kind)` (the generator uses them);
     - `next_video_cycle()`;
     - `take_fault()`;
     - `io_written` (set on every I/O register write).
   - In `video.rs`, `next_cycle` is now `pub(crate)`.
2. **Generator: the `rust/recomp` crate** (added to the workspace).
   - `recomp ROM FLOW_ASM TABLE OUTDIR` reads `build/umk3_l12.flow.asm`
     (which addresses are code, and the labels) and `table.tsv` (instruction
     sizes).
   - It writes `build/recomp/blocks.rs` plus `pNNN.rs` parts: 20,731 blocks
     covering all 52,948 code instructions, generated in 0.16 s.
   - Block boundaries: a block starts at a label, after data, or after a
     block ender. It ends at an instruction that changes PC or ST (jcc, call,
     callr, calla, dsj, dsjs, exgpc, jump, popst, putst, reti, rets, eint,
     dint). It stops before FILL/PIXBLT/LINE, TRAP, ILLOP and unimplemented
     opcodes, which are left to the interpreter. The longest block is 256
     instructions.
   - Each instruction sets `ppc`/`pc`/`bus.now` and calls `cpu.x_*` with
     constants, then adds `bus.take_stall()`.
   - Between instructions, the block returns to the driver if
     `cycles >= h || cpu.io_written || bus.sync_at.is_some()`. It never
     touches PC on exit, so an interrupt taken inside an instruction (by
     `set_st` or an INTENB write) stands.
3. **Wiring in `umk3`:**
   - `rust/umk3/build.rs` sets `cfg(recomp)` when `build/recomp/blocks.rs`
     exists, and the code is `include!`d. `src/recomp.rs` holds the lookup
     table, indexed by `(pc - ROM base)/16`.
   - `main.rs`: `run` now drives a `Machine { cpu, bus, frame, script, wav }`.
     - `pre()` does the driver's per-instruction work: tick, frame end, WAV,
       inputs, `check_interrupt`.
     - `advance()` runs a block if there is one at PC (and at least 256 steps
       remain), otherwise one `step`.
     - The `--recomp` flag turns it on.
   - The block horizon is `h = bus.horizon().min(cpu.next_video_cycle())`.
     `Wolf::horizon()` in `wolfunit.rs` is the minimum of `slice_cycle`, the
     DMA finish time and the stand-in sound board's reply (`hle::Dcs::next_event`).
4. `make recomp`: builds the generator, generates into `build/recomp`, then rebuilds (about 75 s).

## Results so far
- `umk3 run` with `--snd --pic` gives the same final PC, cycles and blits as
  the interpreter at 20M and at 60M instructions.
  (60M: `PC=FF805C80 cycles=171054732 blits=84407`.)
- Speed at 60M: **3.65 s recompiled against 5.04 s interpreted**, about 1.4x.
  Most of the cost is the per-instruction exit check and the `ppc`/`pc`/`now`
  stores.

## Session 2 (2026-12-04, pushed 5f0292a)
- **`umk3 abcheck PROG [STEPS] [run options]`**: A/B lockstep. One machine
  runs recompiled, a second one is interpreted; after each recompiled run
  the interpreter steps the same number of instructions, then PC, ST,
  cycles, registers, I/O registers, IRQ, blits, slice state and frame count
  are compared. RAM/VRAM/palette/CMOS hashes are compared at each new frame.
  Results: 130M instructions with `--snd --pic --inputs build/inp/coin_start.txt`
  (coin, start, fight; 3528 frames) identical, 97.5% of instructions recompiled.
- **Block chaining** (`Recomp::run` in `umk3/src/recomp.rs`): after a block,
  the next block runs straight away unless the horizon is reached, an I/O
  register was written, a sync is pending, a fault is pending, fewer than
  `MAX_BLOCK` steps are allowed, or the block ended with an ST-changing
  instruction (POPST/PUTST/RETI/EINT/DINT; the generator sets bit 31 of the
  return value). The hot code is short loops (2-13 instructions), so before
  this a driver `pre()` ran every ~2 instructions; now every 25-260.
- `UMK3_BLOCKSTATS=1 umk3 run ...` prints the hot start PCs with entries and
  instructions per entry.
- Speed at 60M with `--cmos build/mame/cmos.bin`: CPU only 0.83 s recompiled
  against 2.84 s interpreted (3.4x); with `--snd --pic` 3.43 s against 5.47 s:
  the DCS/PIC emulation (~2.6 s) is now the bottleneck.
- Also identical: 130M with `--cmos build/mame/cmos.bin --inputs ...` and
  HLE sound (2816 frames), with chaining on.
- `umk3 play ... --recomp` runs the recompiled code (builds; not yet tried
  in a window). `UMK3_FLAGS=--recomp tools/dcs_check.sh`: 76/76 latch
  accesses match MAME in 60 s.
- Note: without `--cmos` the game sits in a loop at FFBA0E20 (no blits in
  60M); the HANDOFF reference numbers use `--cmos build/mame/cmos.bin`.

## Session 3 (2026-12-04, pushed): sound CPU spin-loop skip
- Profiling (`UMK3_ADSPPROF=1 umk3 run ... --snd ...` prints the ADSP's hot
  program addresses at exit; `UMK3_ADSPPROF=FILE` also dumps program RAM as
  24-bit big-endian words) showed 81% of ADSP instructions in two
  3-instruction wait loops, 0137 and 013D:
  `AR = IMASK; AF = AR - AY0; IF GE/LT JUMP back`.
- `Adsp::run_slice` now skips them exactly. On a short backward conditional
  jump (< 16 words) it records the CPU state (`Key`), the bus's effects count
  (`Bus::effects`: writes and I/O reads; the DCS board counts them) and the
  cycle count. If the next arrival has the same state, the same effects count
  and no events, nothing in the loop can change before the slice ends
  (interrupts are only checked at slice start or by the CPU's own writes),
  so the whole iterations left in the slice are skipped. MAME does the same
  for a jump to itself (icount = 0).
- 60M main instructions, `--cmos --snd --pic --recomp`: 3.43 s to 2.03 s.
  ADSP instructions executed 274M to 54M. WAV byte-identical to the pushed
  version's, same final state; also byte-identical over 130M with the
  inputs script (gameplay sound), and `dcs_check.sh` 76/76 with --recomp.
- What is left in the ADSP is real work (mixing loop 0115-011D etc.) and
  the 744k slices; an ADSP recompiler would have to handle program RAM.

## Session 4 (2026-12-04, pushed 0bb06bd): sound CPU recompiler
- `rust/umk3/src/dcs/adsp_recomp.rs`. The DCS program is in RAM, so code is
  found by a run: `make adsprecomp` (UMK3_ADSPGEN=build/adsp_recomp, 130M
  interpreted with the input script) writes `build/adsp_recomp/blocks.rs`
  at exit; `build.rs` sets `cfg(adsp_recomp)`. `--recomp` enables it
  (`Dcs::enable_recomp`, called from `load`).
- Discovery keeps one program-RAM snapshot per code version (a new one when
  an executed word differs: the power-on program differs from the one
  loaded after the main CPU resets the board at ~201M cycles); 10 versions,
  294 blocks, 1909 instructions. Block starts: jump/return/interrupt
  targets (non-sequential PCs) and code after gaps; max 48 instructions.
  One start can have several versions, tried in order.
- Each instruction is `cpu.exec(bus, CONST)`: `Adsp::step` split into fetch +
  `#[inline(always)] exec`; the decoding helpers (`compute`, `alu`, `mac`,
  `shift`, DAG, register access, `condition`) are `#[inline(always)]` so the
  opcode folds. Interpreter speed unchanged.
- Protocol (`Bus::run_block`, called at the top of `run_slice`'s loop): a
  block continues only while `pc` is the next address (or its own start,
  so DO loops spin inside), no events, no abort, no covered program write
  (`Board::code_written`), no short backward jump (spin check) and more than
  one cycle left; the instruction that fails that is left for `run_slice`
  to finish exactly as after an interpreted step.
- Validity: blocks keep their words; a write to a covered address (DM view
  of external PM too) bumps an epoch; blocks re-check their words once per
  epoch, and a mismatch falls back to the interpreter.
- `abcheck` now runs the recompiled sound CPU on one side and the
  interpreter on the other, and compares the ADSP state (`Dcs::ab_state`:
  registers, cycles, stacks, DM/IRAM hash) at every main-CPU block exit.
- `UMK3_ADSPPROF=1` also prints block runs, interpreted steps (mid-block vs
  outside any block), the epoch and the hot blocks.
- Speed (60M, --cmos --snd --pic): DCS run_slice 1.13 s interpreted, 0.46 s
  recompiled; whole run 2.03 s to 1.51 s with --recomp (4.15 s interpreted).
  What is left is real work (multifunction ops with DAG data access through
  `Board::data_read/write`) and ~740k slices with spin detection; Ir counts
  no longer track wall time well.

## Session 5 (2026-12-04): cheaper video, PIC idle skip, scheduler head
Profile (callgrind, 20M with sound, PIC, `--recomp`): 4.49G -> 3.39G
instructions. 60M with the saved CMOS: 1.51 s -> 1.24 s.
- `Frame::draw`: scanlines are copied into `Frame::px` only with `--snap`
  (and in `play`). The display timing and interrupts run either way. This
  was 17% of the run.
- PIC idle skip (`Pic16c57::run`/`spin`): its program waits in
  `09A CLRWDT; BTFSS PORTC,7; GOTO 09A` for the main CPU's clock bit, which
  cannot change during the PIC's part of a slice. When a short backward
  GOTO arrives with the same state as last time in this run (`Key`:
  everything except the cycle count, and, while Timer 0 counts instruction
  cycles, its value and prescaler), the whole iterations that fit are
  skipped. Timer 0 is advanced in bulk, which equals adding cycle by cycle.
  A loop that reads TMR0 is never skipped. Off when `Ports::traced`
  (UMK3_PICLOG). The PIC's final state (registers, RAM, TMR0, cycles) is
  identical with and without the skip.
- `Wolf::ext_head`: the screen timers are computed directly instead of
  through an iterator chain.
Checked: abcheck 130M identical, 130M/60M WAVs equal to the baseline,
dcs_check 76/76 with `--recomp`, `--snap` frames byte-equal to the
session-3 baseline build.
Remaining: main-CPU recompiled code + bus ~50%, DCS ~32% (`b_0115_0`
mixing loop; per-instruction exit checks), PIC ~5%.

## Session 6 (2026-12-04): memory fast paths, blitter rows, ADSP loop end
New reference run (gameplay, closer to `play` than the boot-only 60M):
`run PROG 130000000 --cmos build/mame/cmos.bin --gfx build/umk3_l12_gfx.bin
--snd build/umk3_snd.bin --pic build/umk3_pic.bin --inputs build/inp/coin_start.txt --recomp`
emulates 50.9 s of game time. Wall time 2.83 s -> 2.58 s (about 20x real time);
interpreted 7.55 s -> 6.81 s. 60M boot benchmark 1.21 s -> 1.00 s.
Measured split before the last two changes (Instant timers, since removed): blitter 0.60 s
(now 0.41 s), DCS 0.94 s (now 0.85 s), PIC 0.19 s, the rest main CPU + video.
- `Wolf::read_word`/`write_word`: RAM and ROM inline, the rest in
  `read_slow`/`write_slow` (the palette-queue stall range stays slow). In
  recompiled code an immediate fetch at a constant PC folds to one load.
- Blitter: an unscaled row that does not wrap at XPOSMASK and whose source
  and destination are in range is drawn by `span`/`run` (visible run
  between the clip edges computed once, no per-pixel checks, one loop per
  direction and nonzero op). Other rows use MAME's per-pixel loop. The old
  `draw` is kept as `draw_ref` (test only); `draw_matches_reference`
  compares them on 30k random blits (fails if `span` is broken on purpose).
  Branchless writes were tried and were slower.
- DCS `Board::data_read/write`: DM, IRAM and the sound ROM bank inline; the
  bank offset is cached (`set_bank`) instead of a modulo per read. No
  measurable gain alone.
- `Adsp::exec`: the DO-loop end handling moved out of line (`loop_end`,
  cold). It was inlined with a condition jump table into every recompiled
  instruction. DCS 0.94 s -> 0.85 s.
Checked: 60M and 130M WAVs byte-identical to the session-5 build; 92
`--snap --every 30` frames (130M with gfx) byte-identical; interpreter
final state unchanged; all tests pass; abcheck 130M with gfx and inputs
identical (97.5% recompiled); `UMK3_FLAGS=--recomp tools/dcs_check.sh` 76/76.
Notes: `run` without `--gfx` draws from an empty ROM (every row goes the
slow way), so time gameplay with `--gfx`. The 60M boot benchmark spends
16% in one delay loop (FFB9F390, `MOVE A0,@187FFB0h; DSJS A1`, 2.5M
iterations); an exact skip for such loops is possible but only helps boot.
In DCS, about 30% is outside the blocks (slice loop, spin detection, 2.2M
interpreted steps); 1.6M slices.

## Not yet verified / next steps
1. ~~A/B lockstep~~ done (`abcheck`). Still to do: run `compare` (MAME lockstep) with
   `--recomp`, and `tools/dcs_check.sh` and `tools/pic_check.sh` with
   `--recomp`. These scripts call `umk3 run`, so add a pass-through for the
   flag.
2. `compare` doesn't take `--recomp` (abcheck against the interpreter,
   which matches MAME, covers it). `play --recomp` needs a manual try.
3. Check the frame and input timing. `frame_end`/`apply_inputs` only run in
   `pre()`, so with blocks they run less often. VCOUNT changes only in
   `video_update`, which is bounded by `next_video_cycle`, so it should be
   fine. Confirm it with an `--inputs` run plus `--snap` against the
   interpreter.
4. Make it faster without losing exactness:
   - fold `ppc`/`pc` stores into one store at exit (pass the address in the
     return value);
   - skip the exit check after instructions that cannot touch I/O or sync
     (ALU and register-only ops);
   - turn the in-block `jcc` into Rust control flow (loops within a
     function);
   - specialise the `x_*` calls on constant `kind` (they already inline, so
     the `match kind` should fold away; check the asm).
5. Blocks are keyed only by start PC. A PC in the middle of a block (an
   interrupt return, or `RETS` into the middle) falls back to the interpreter
   until it reaches a block start. The `--recomp` coverage stat (interpreted
   vs recompiled instructions) is not measured yet; add a counter.

## Gotchas
- After changing `ops.rs` signatures, regenerate (`make recomp`), or the old
  `build/recomp` will not compile. To build without it, delete
  `build/recomp/blocks.rs`.
- The background shells `bj2v2f8gb`/`bffemo0md` from the earlier PIC
  lockstep are stale waiters; ignore them.

## Session 7 (2026-12-04): back to the decomp (naming)
- `umk3 run ... --watch ADDR[+N][,..]`: logs every change of the watched RAM
  words (frame, writing PC, return address at SP, A8, A13); interpreter only.
- `symbols.txt` structs: `struct player p1=10609A0 p2=1061550` then `.C0 health`
  names both copies (flow.py `load_symbols`).
- Named (see symbols.txt comments): display/DMA interrupts, the process system
  (main loop, sleep, create, kill, die, find, node layout), object free list,
  lists and insert, the player block (state, obj, proc, char, health, press and
  release histories), game states (from --snap screens), character ids (the
  "<NAME> WINS" table at FF99E610, two checked on screen), damage_player and its
  per-character hook, random helpers, inline switch tables, anim script step,
  sound call, fatal error handlers.
- Checked: `make recomp` with the new labels gives the same 60M state, recompiled
  and interpreted (PC=FF805C80 cycles=171054732 blits=84407).
- Note: /tmp (2.7 GB) filled up (2.3 GB of it another project's Claude temp
  files); large outputs now go to build/tmp/ (gitignored).

## Session 8 (2026-12-04): object fields, move tables
- symbols.txt `struct obj reg=A8` / `struct proc reg=A13`: flow.py appends
  `; A8.xpos` comments (695+ lines). `ADDR NAME code` adds a code entry.
- Object fields: velocities/positions (16.16), z sort key, mirror flag, frame,
  blit parts. Buttons 0 hp 1 lp 2 bl 3 hk 4 lk 5 run (input script with each
  button, build/tmp/buttons.txt style: append presses after frame 2600).
- 132 per-character button handlers named from button_press_moves /
  button_release_moves (generated, see the comment in symbols.txt); 9 of them
  were not code in the listing before (now `code` entries). Every handler is
  `MOVI movelist,A14; JR special_move_scan`.
- Move matching: sequence codes 0-5 are buttons (press_hist), 6+ stick
  (stick_hist = player +3D0h); the first code picks the history.
- Checked after the new code entries: `make recomp`, 60M state unchanged
  (PC=FF805C80 cycles=171054732 blits=84407), abcheck 130M with inputs identical
  (97.5% recompiled).

## Session 9 (2026-12-04): special-move lists
- Stick codes 6 up 7 down 8 left 9 right (screen directions), from an input
  script with each direction. Move entry: window, sequence for facing right,
  sequence for facing left, 0-terminated, newest first.
- `tools/moves.py` / `make moves` -> build/umk3_l12.moves.txt. Checked against
  known UMK3 moves: Kitana fan throw/lift/square wave, Kabal fireball and
  animality, Liu Kang and Scorpion babalities, Liu Kang fire fatality.
- Kinds named in symbols.txt (move_kind_table comment); 25 handlers are custom
  code rather than `MOVI list,A14; JR special_move_scan`, not decoded yet.

## Session 10 (2026-12-04): move masks, stick moves, inline checks
- Move entry +0h/+20h: buttons P1/P2 may hold (input bits IN1<<16|IN0); the
  move fails if any other is held (move_buttons_ok). Sonya's two LK combos
  have P1's LK bit in the P2 mask (ROM data bug; P2 holding LK fails them),
  not tried in the emulator.
- Stick events dispatch like buttons with A0 = 6-9; the press table has rows
  6 (up) and 7 (down); moves.py prints them.
- moves.py decodes inline checks in custom handlers (MOVI masks/sequence +
  CALLR match_input_seq): 12 of 27 custom handlers. The rest (Kano, Jax,
  Sub-Zero, Cyrax, Shang Tsung, Smoke...) are custom code to read.

## Session 11 (2026-12-04): process ids, camera
- `umk3 run ... --procs F1,F2` lists the active processes (id, sleep, resume
  PC) at those frames (also with --recomp; checked at block exits there).
- Process ids named in symbols.txt (comment under struct proc); camera_proc
  (id 6), scroll_x / scroll_x_px (checked with --watch: 190h at round start).
- symbols.txt struct fields can be marked `long`; flow.py then names the high
  word too (`; A8.xpos+10h`).

## Session 12 (2026-12-04): damage flags, forced reactions
- obj +160h bits 11/12 (half/quarter damage) are set by reaction handlers;
  each flags bit has a set/clear routine (FF9AFF10.., store at FF9B08E0).
- force_reaction (FFAC9CF0): the attacker sends the opponent's process to
  reaction_dispatch with A10 (via its saved A10) -> reaction_table (123).
  opp_set_entry (FF9B8B20) is the general "redirect the opponent" routine.
- Process +140h/+170h = opponent's object/process (fighters, button events).
- ROM text near reaction_table: the hidden "RELLIM OHCANEP" realm message.

## Session 13 (2026-12-04): attacks and hit reactions
- `umk3 run ... --at ADDR[,..]` logs each arrival at an address (previous PC,
  frame, A0/A8/A10/A13); interpreter only.
- Hits: attack_check (FFAFF400, 49 call sites) takes an attack id; attack_desc
  looks it up in attack_lists[char] (descriptor: box, hit<<8|block reaction,
  damage<<8|byte, word). A hit calls damage_player and sends the victim to
  hit_reactions[n] (= reaction_table + 2 entries); a block goes through
  block_reactions. force_reaction's two callers use indices 0 and 1 only.
- Checked with --at/--watch: Reptile's attack 0Bh (26 dmg, reaction 0Ah ->
  FFAE9090) on Kitana at frame 2532-2533.
- tools/attacks.py / make attacks. Attacks 0-0Eh are the same for all 15
  playable lists (normals); Motaro and Kahn have their own.
- Normal attack ids named with tools/inputs/two_player_normals.txt (P2 joins
  and stays idle, so P1's attacks are not interrupted): 0 HK 1 LK 2 HP 3 LP
  4 sweep 5/6/7 crouch LP/HK/LK 8 uppercut 9/A jump-up P/K B/C angled jump K/P
  D roundhouse E F+LK. do_attack (FFAFEFE0); fighter process +350h = attack id.

## Session 15 (2026-12-04): game states
- All game_state values mapped (list in symbols.txt above the player block):
  from screenshots (1 2 4 5 7 0Dh 14h, 5 = "<NAME> WINS") and strings near
  each setter (3 credits, 8 diagnostics, 0Ah initials, 0Bh game over, 0Ch
  lock-up screen, 12h hidden realm, 13h kombat kode); 9 and 11h are guesses.
  Routines named per state (round_setup, round_result, credits_screen, ...).
- Unreached code-like words at FF80CCF0-FF80D070 (decode as MOVE @p1_char
  etc.): a coverage lead.

## Session 16 (2026-12-04): our own execution traces, dead code
- `umk3 run ... --pcs FILE` (interpreter) writes executed addresses; `make pcs`
  -> build/pcs/{attract_long,coldboot,coin_start,two_player}.pcs; the Makefile's
  PCS now includes build/pcs, so flow.py trusts them like the MAME traces.
  Strong (vector/trace-reached) instructions 21013 -> 25933; 32 new.
  41 MAME attract PCs are not in ours (its session's start state).
- Unreferenced code-looking regions marked `unref_*` code in symbols.txt
  (+420 words, problems 0), incl. unref_fight_list at FF80CCF0.
- `--jumps FILE`: register-jump targets (SITE TARGET COUNT); make pcs writes
  build/pcs/*.jumps; flow.py --jumps comments them (`; -> ...`, 208 sites) and
  adds xrefs/labels for JUMP/CALL. 87 of the 173 indirect transfers resolved.
  New labels change recomp block starts: re-checked (see below).
  Checked: make recomp, 60M state unchanged, abcheck 130M identical (97.5%).

## Session 18 (2026-12-04): more trace sessions
- tools/inputs/test_menu_0..7.txt: TEST in attract (IN2 bit 4 -> state 8),
  stick down N, HP opens each menu item (switch test, bookkeeping, audits,
  adjustments, utilities, hardware info, volume, hiddens); in make pcs.
- coin_start in make pcs now runs 420M: lose -> credits (3) -> game over (0Bh)
  -> kombat kode (13h) -> attract (1); those states confirmed in symbols.txt.
- Strong instructions 25933 -> 28605, trace entries 952; indirect transfers
  with observed targets 87 -> 96 (77 unknown).
  Checked: make recomp, 60M unchanged, abcheck 130M identical (97.5%).

## Session 19 (2026-12-04): reading the indirect jumps
- flow.py writes the unresolved register jumps, with context, to
  build/umk3_l12.flow.indirect.
- Report-time pass (exploration unchanged): a JUMP/CALL Rn whose Rn was last
  set (straight-line, walking back) by MMFM SP/A12 or MOVE *SP+/*A12+ is a
  return (28: routines that pop their CALLA return address, sleep, JUMP A11);
  ADDI T,Rn; MOVE *Rn,Rn,1; JUMP/CALL Rn reads table T while entries are code
  (7, incl. the reaction dispatch FFAD5BF0 via reaction_table, move_kind_table,
  a random pick FF9713E0 with 11 entries; the reader takes 12).
- 173 = 28 returns + 103 resolved + 42 unknown (diagnostics B-register links,
  pointers from object/process fields, caller-passed A10/A11 continuations).
- Checked: make recomp, 60M unchanged, abcheck 130M identical (97.5%).

## Session 20 (2026-12-04): special-move dispatch, move entries
- Move actions are mostly stubs "MOVK n,A0; JR common" -> one of three
  dispatchers with tables (move_dispatch_1/2/3, move_table_1/2/3 in symbols.txt).
  move_dispatch_2 bounds A0 <= 1Dh but its table has 29 entries (0-1Ch); no stub
  passes 1Dh (latent off-by-one in the ROM).
- tools/moves.py --entries writes handler/action/pre-check addresses
  (build/umk3_l12.moves.entries, 309), passed to flow.py: 37 were not code
  before (e.g. the stub FF9D73F0 showed as DW). +114 code words, problems 0.
- Tried mapping special moves to attack ids statically (action -> dispatcher
  -> table entry -> call graph -> attack_check A0 constant): only 3 moves reach
  one (Jax B F / F F B B +HP+LP+LK and Kung Lao's F D F +RN, all 13h). Needs
  runs doing each special instead.
- Checked: make recomp, 60M unchanged, abcheck 130M identical (97.5%).

## Session 21 (2026-12-04): special moves done in runs
- Select screen: the cursor skips hidden squares; tools/specials.py GRID holds
  the (right, down) moves per character, found by watching P1 char (1060A30).
- tools/specials.py writes per-fighter scripts (two players, P2 idle Scorpion,
  moves from frame 2620 every 150 frames, 2-frame steps); make specials runs them
  with --at attack_check,damage_player,<actions> (8 parallel, ~1 min) and writes
  build/umk3_l12.specials.txt. 62 of 102 moves ran; e.g. Kitana fan throw:
  action FF9D7E90, attack_check 13h every frame until the hit, 22 damage.
- Not run: the shared action FFA27F70 (11 kind-0 moves like U U B +LK+BL; never
  fires, maybe needs a state), Shang Tsung's morphs, moves after a knockdown or a
  side switch. Some moves hit without attack_check (Sheeva's stomp, Liu Kang's
  F F +HP+LK): another damage path to find.

## Session 22 (2026-12-04): one fight per special move
- tools/specials.py now writes one script per move (build/specials/NN_KK.*),
  each a fresh fight: 75 of 102 moves ran (was 62). make specials ~3.5 min.
  (Old per-fighter NN.* files there are ignored; the tool deletes nothing.)
- The 18 that never ran share action FFA27F70 = stage_fatality; pre-check
  stage_fatality_check needs stage (RAM 1062260) 0, 7, 0Ah or 0Ch: game_state
  11h is the stage fatality (FFADF330 branches on the same stage values).
- Damage without attack_check: damage_obj (FF9B2B50, A8 victim, A10 damage) and
  damage_opponent (FF9B2AA0) from move code (Sheeva's stomp); Liu Kang's
  fireballs reach damage_player via the hit path at FFAFFAD0 without entering
  attack_check (another entry to find).

## Session 23 (2026-12-04): attack_check's other entries
- Traced Liu Kang's fireball with --at on every label in the attack code: it
  enters at FFAFF210 = attack_check_box (A0 id, box from A1/A2 instead of the
  descriptor; from FFAB6010). Also attack_check_desc (FFAFF3C0, A0 = descriptor)
  and attack_test (FFAFF3E0, B1 = 1: carry = overlap, nothing applied).
- make specials logs the _box/_desc entries too: Liu Kang's F F +HP+LK and
  F F +LP+LK are attack 11h. The only damage without an attack id left is
  Sheeva's stomp (damage_obj).

## Session 24 (2026-12-04): finishers
- `umk3 run ... --poke A=V@F[,..]`: writes RAM word A = V at frame F (interpreter);
  A may be `[P]+OFF` (OFF bits past the long at P, read then), e.g.
  `[10609D0]+90` = P1's obj xpos integer.
- `make finishers` (tools/specials.py finishers/freport, ~4 min on 8 cores):
  one run per fatality, stage fatality, animality, friendship and babality
  (113). Each wins rounds 1 and 2 by poking P2's health to 1 and putting P1
  next to P2 for an HP (fights start at frame 2552 for every character), then
  in the finish-him phase (round_end = 3, ~3208-3510) puts the fighters at the
  distance the pre-check wants (read statically from its MOVI A5/A6 or
  CMPI X,A3 + JRC/JRHI) and does the code. Report:
  build/umk3_l12.finishers.txt. **112 of 113 run**; stage fatalities set
  game_state 11h (now seen).
- What the scripts had to learn (all ROM behaviour):
  - a code of buttons ends with the trigger press (press_hist already holds
    it), so LK RN RN HK +HK is four presses, not five; same for a stick code
    ending in its list's direction;
  - attack buttons in a code need the window's spacing (the fighter must be
    grounded and not attacking: fighter_grounded, process +210h bits 1Ch);
  - U in a code jumps unless BL is held; but friendships/babalities fail
    after any BL press (finisher_check? reads bl_press_frame);
  - "hold" codes: buttons_held_exactly (e.g. BL+RN held through Smoke's
    D D F U, Liu Kang's U D U U); release codes (^HP) hold the button from
    round 2's winning hit (Shang Tsung's animality also wants HP held 40h+
    frames: frames_since_press); Sonya's friendship wants down still held.
  - animalities need mercy_given (poked here; mercy itself is not run).
- Jade's B F B F B F +LP fatality (FF9DDE20) fills the 6-code field with no 0,
  so match_input_seq reads on into the facing-left copy: 12 codes
  (F B F B F B B F B F B F) within 48 frames, and her B F +LP (window 16,
  checked first) must not match, so the last B must be 17+ frames old. Done by
  hand with 1-frame taps (build/tmp/jt1.txt; the fatality ran); a repeated
  direction needs 2+ neutral frames to be logged twice. moves.py now notes it.
- Named: round_end, mercy_given, timer digits, finish_him_start/allowed,
  button_frame_ptrs, bl/hp_press_frame, frames_since_press,
  buttons_held_exactly, x/y_distance, fighter/opp_grounded, stick_held, mercy,
  mercy_check, check_pass.
- Checked: make recomp, 60M unchanged (PC=FF805C80 cycles=171054732
  blits=84407, recompiled); old specials scripts byte-identical. abcheck not
  rerun (names only, no new block starts).
- Next: run mercy itself (round 3), Shang Tsung's morphs, the 42 unknown
  indirect jumps.

## Session 25 (2026-12-04): mercy
- Animalities in `make finishers` now go through a real mercy instead of
  poking mercy_given: P2 wins round 2 (P1's health poked, P2 hits with HP,
  IN0 bit 12), P1 wins round 3, mercy D D ^RN (RN held 60 frames, 0B0h apart),
  the fight resumes (~4047) and P1 wins again (~4150), animality at 4250.
  All 18 animalities run after the mercy; still 112 of 113 (Jade).
- mercy_check: process 5 waiting at FF812CD0 (finish him), both players'
  wins (player +F0h) nonzero, no mercy yet, distance A0h+, RN held 30h+.
  mercy takes one win back from the winner and replays the round intro.

## Session 25b (2026-12-04): Shang Tsung's morphs
- Morph actions are stubs `MOVK n,A9` (Kano: `CLR A9`) + `JR shang_morph`
  (FF9D8DD0); make moves labels each entry "morph <name>". The character
  shows in obj +1F0h for 200h frames (p1_char does not change).
- His LP, BL and D press handlers run shang_sonya_check first (LP+BL+RN held
  exactly and down held -> Sonya), then an ordinary list that moves.py did not
  print before (now "list X (after the check Y)"): morphs to Jax, Scorpion,
  Cyrax, Kano, Jade, Liu Kang, plus a stage fatality and a friendship.
- Morphs to Mileena, Ermac and classic Sub-Zero need mileena_unlocked /
  ermac_unlocked / classic_subzero_unlocked (10621E0/F0, 1062200; from CMOS
  slots 1Fh-21h = EDB0h at boot, or the kombat kode). make specials now pokes
  them at frame 2500 (after the pick: set earlier, the select grid changes).
- 20 morph targets: every fighter but Smoke (and Shang). All run in make
  specials (also: codes ending in their trigger are not pressed twice, BL
  held through U codes that allow it; U U +RN+BL FF9D7390 now runs too).
  Specials not run: 23 (stage fatalities in make finishers, and others).
- make finishers: 114 of 115 (Shang's two new ones run; Jade as before).
- Checked: make recomp, 60M unchanged, abcheck 130M with inputs identical
  (97.5%).

## Session 26 (2026-12-05): traces from the move runs, register jumps
- make specials / make finishers now record --pcs and --jumps per run and merge
  them into build/pcs/specials.{pcs,jumps} and finishers.{pcs,jumps}
  (merge_traces in the Makefile); flow.py reads them like make pcs's.
  Instructions reached from vectors or traces: 28605 -> 40443 (trace entries
  952 -> 2021).
- Register jumps: 176 = 24 returns (14 of them B-register links: the
  diagnostics' MOVI routine,Bn; EXGPC Bn calls, returning with EXGPC Bn, also
  after MOVE Bn,Rx ... MOVE Rx,Bn) + 128 observed/table + 24 unknown (was 42).
  The rest take caller-passed or process/object-field targets.
- unref_sabotage (FFB8E2A0, symbols.txt): unreferenced, picks one of five at
  random (both/P1/P2 health 0 then restart the fight, hang, or P1 char = P2's).
  The only disguised constants in the ROM (MOVI/SUBI or ADDI sums for the
  health addresses and FF80D840). Nothing computes its entry; how it is
  reached (if at all) is open.
- Checked: make recomp, 60M unchanged, abcheck 130M with inputs identical
  (97.5%).

## Session 27 (2026-12-05): the most-called helpers
- Went down the unnamed functions by caller count (build/umk3_l12.flow.funcs);
  named 811 -> 891 of 4110. Names and notes at the end of symbols.txt.
- Seen in runs (--watch, --at; input build/tmp/jump.txt, walk.txt = specials
  00_00 up to 2600 then U, F, B, U+F, U+B):
  - obj +20h gravity: 8000h per frame in a jump (yvel starts -0Ah), added at
    FF805A40 inside fighter_clamp_x (which also keeps x within the view
    +3Ah..+15Fh and zeroes xvel at the edge unless flags bit 0Ah).
  - player +A0h xvel_want: 3.8000h walking forward, -2.4000h back; the push
    pass (FF96F5A0) copies it into obj xvel (adjusted when the fighters touch).
- Read, not run: proc +1D0h/+1E0h anim rate/count, +1F0h action, +200h
  ground_y, +290h air_routine; fighter_jump (A0 x, A1 yvel, A2 gravity, A3
  rate, 0Dh = keep; A9 animation; returns on landing); char_anim/_alt (per
  character animation tables), anim_tick/set_rate/play_n, segment skips,
  flips, process_kill_id/replace/create_once, spawn_misc_proc (table includes
  health_fill_proc), shake_screen, sound_send, char_sound, vram_clear.
- `--watch` takes only absolute addresses (no [P]+OFF like --poke); P1's
  object was 1030450 in these fights (10609D0 = 0450 0103 at frame 2456).
- CMOS adjustments (FFB90B90 etc. were not text): 4-byte slots at
  1408000 + 40h*n, checksum word 1408B00, defaults table FFB915B0; adj_get /
  adj_set and the byte/word/long CMOS accessors are named. The unlock flags are
  adj_get(1Fh..21h) == EDB0h (FF818270).
- Checked: make recomp, 60M unchanged (--cmos; PC=FF805C80 cycles=171054732
  blits=84407, recompiled and interpreted), abcheck 130M with
  tools/inputs/two_player_normals.txt identical (97.8%).
- Next on the caller list: font drawing FFB9DE20 (glyphs FFB9C530), the
  reaction helper FFAEB880 (action 503h), flags setters FF9B04F0-FF9B08E0,
  FFB0DF70 (process 201h from a table of 0Dh), FF9B6FF0, FF9B6460.

## Session 28 (2026-12-05): flags bits, palettes, reactions
- obj flags (+160h) bits read from their tests: 1 anim_tick's stepper, 3 the
  throw check (FF825520, range 40h) skips the opponent (guess: no_throw?), 4
  draw a shadow at floor_y (FF801480: parts squashed to 1/4 height), 5 keeps
  the shadow off, 7 the camera uses ground_y, 8 attack_check skips it, 0Ah no
  edge clamp / push / camera. Set/clear routines named (flags_set_*).
- Palettes: palette_get / palette_release (5Ah slots at 105BB30, use counts),
  obj +140h palette; obj_remove / obj_delete (+ list1 variants).
- hit_react_begin (FFAEB880): seen with --at in the two_player_normals run, the
  victim calls it the frame after damage_player (from FFAE9130, FFAE86F0);
  react_common (FFAEE630), proc +390h hit_count (was react_count), +190h attached_obj.
- diag_text (FFB9DE20): the boot diagnostics' RAM-free text drawer ("REVISION
  1.2", "SOUND SYSTEM VERSION"); char_long/char_word/char_jump (per-character
  tables; the finisher actions jump through char_jump).
- obj +1C0h side (1 P1, 2 P2), side_word; read_dips? (187FFA0).
- Named 891 -> 938 of 4110.
- Checked: make recomp, 60M unchanged (--cmos, recompiled and interpreted),
  abcheck 130M with two_player_normals identical (97.8%).
- Next: FFA27C90/FFA274C0 (finisher sound/flow), FFB0DF70 (process 201h
  table), FF9B6460 (screen reset?), FFAB5540, FF9B87F0 (move an object along).

## Session 29 (2026-12-05): finishers' kind, blood, HUD
- finisher_kind (1062130), watched in make finishers runs 00_00..00_04:
  1 fatality, 2 stage fatality, 3 animality, 4 friendship, 5 babality,
  FFFFh at the end (finisher_end, FFA27C90). finisher_begin (A1 = kind),
  fatality_begin.
- blood_effect (FFB0DF70): --at in the normals run, called from the hit
  reactions on both hits (A0 = 2, 4); --snap frame 3712 shows the red splash
  on Scorpion (also both shadows on the floor). dip_options: read_dips? bit 0 ->
  no_finishers (10621C0), bit 1 -> no_blood (10621D0); which DIP is unchecked.
- hud_setup / hud_blits / hud_on, screen_reset(_hud), video_reset?, obj_shake,
  obj_copy_pos, move_to_opponent, move_begin (start of most move actions),
  obj_set_palette, spawn_side_proc (800h P1 / 700h P2).
- Named 938 -> 959 of 4110.
- Checked: make recomp, 60M unchanged (--cmos, recompiled and interpreted),
  abcheck 130M with two_player_normals identical (97.8%).
- Next: FFB397A0, FFB04340 (proc +210h bit 5), FFB2BBF0, FF9B3440 (process
  109h + object), FFB71630, FFAA8220.

## Session 30 (2026-12-05): palettes by side, the CPU opponent, combos
- fighter_palette / main_palette_ok: P2 in a mirror match (and Shang Tsung
  showing the opponent's character) takes the second palette, flags bit 6.
- The computer opponent: fighters_create (FFB00BA0) starts process 1/2 at
  human_fighter_proc (FF81F160) when that player's state is 1, else at
  cpu_fighter_proc (FFB20CB0). The CPU code is FFB20CB0..FFB3Axxx (337
  functions). --at in the attract run (1500M, --recomp): cpu_react
  (FFB2BBF0) every frame for both demo fighters. Our specials/finishers runs
  are 2-player (P2 idle human), so they never reach it; coin_start (1P vs
  CPU) and attract do.
  cpu_think (FFB210E0): distance bands 45h / 78h / F0h, random lists,
  cpu_skill < 6 picks another list at long range.
- cpu_skill (1062270, 0-9; 9 in attract, FF9BE0A0), human_streak (1062280:
  FFFFh after coin_start's 2-0 loss), cpu_level (1062FB0, 0-3: skill floor and
  step), cpu_skill_update (FF815D40) at the end of a 1P match.
- Combos: proc +390h hit_count, +370h hit_damage, watched on P2 in the normals
  run (1Ah added at FF9AF3A0, count 1, both cleared by combo_end FF9AECE0 when
  the victim recovers); combo_end shows count and percent (damage * 100 / A6h)
  through misc process 0Dh when 2+ hits.
- Named 959 -> 984 of 4110.
- Checked: make recomp, 60M unchanged (--cmos, recompiled and interpreted),
  abcheck 130M with two_player_normals identical (97.8%).
- Next: the CPU code (cpu_think's branches, FFB26F00 per-character answers,
  FFB29000), with a 1P-vs-CPU input script to trace it (coin_start loses fast;
  a script that survives longer would cover more).

## Session 31 (2026-12-05): run --bot (plays P1 through towers)
- `umk3 run ... --bot` (rust/umk3/src/bot.rs, works with --recomp): plays P1
  from RAM every frame. Fights: P1's health back to A6h each frame, then a
  counter-planner on the CPU's action word (proc +1F0h): sustained block vs
  1xxh/6xxh, low block vs sweeps, uppercut vs jumps (30Ah/308h/2xxh), throw
  up close (the CPU throws at dx ~0Ah otherwise) and vs blocks, HP strings
  while it reels (5xxh), walk in otherwise. Menus: coin+start in states 1/3/0Bh,
  HP every 30 frames elsewhere. UMK3_BOTLOG=1 logs CPU actions, the hits P1
  takes (action, attack, dx), plans, round_end/wins/health changes.
- Fallback ("forced" in the output): a time-out with both bars full loses for
  the 1P side (seen: p1 state 0, game over), so if the CPU is untouched with
  3 s left its health is set to A5h. 5 of 49 rounds in the 7G run.
- Result (7000M instructions, --recomp, 3m16s): three complete towers, each
  through Motaro (18h) 2-0 and Shao Kahn (19h) 2-0; beating Kahn gives
  round_end 1, wins 2-0, then game_state 0Bh (the ending path, then 14h mode
  select; the bot starts again).
- Action codes mapped with an input script on P1 (symbols.txt .1F0); the
  CPU's 116h (attack 0, from ~40h) is a walk-in string the bot can't block
  once the first hit lands; at cpu_skill 9 most rounds go to time.
- Also seen on screen (time-out snapshot): "6 HITS 30% DAMAGE", the combo_end
  display.
- Next for the bot: pre-emptive block when the CPU walks in at skill 9,
  projectile answers (jump over at range), and choosing the tower/fighter
  (it takes the defaults: Kitana, the first tower).
- Checked: 60M unchanged (recompiled and interpreted), abcheck 130M with
  two_player_normals identical (97.8%); --bot is off unless asked.
- Coverage run: run --bot 4500M interpreted with --pcs/--jumps (two towers,
  Motaro, Kahn, ending; ~6 min), now part of make pcs (build/pcs/bot_tower.*).
  2146 executed addresses no earlier trace had (739 in FFB1xxxx, likely the
  bosses; reactions FFAA-FFAE; FF98/FF99, FFA8 after-tower screens). flow.py:
  reached from vectors/traces 40450 -> 42204 (trace entries 2021 -> 2172),
  unknown register jumps 24 -> 21, listing 53349 -> 53353 instructions (it
  confirms code rather than finding new regions). The bot's runs differ
  between --recomp and the interpreter (it acts at frame ends, which fall on
  different instruction boundaries), so the traced run is interpreted.
  Checked after: make recomp, 60M unchanged, abcheck 130M identical (97.8%).

## Session 32 (2026-12-05): the bosses, blood drops, the tower screen
- Method: build/pcs/bot_tower.pcs minus every other trace (2146 addresses),
  grouped by containing function; then `run --bot --at ...` (interpreted,
  4500M, UMK3_BOTLOG=1, log build/tmp/botat.log) to see which fight each
  routine runs in, and `--snap` for the tower screen.
- Bosses: char_case_inline (inline word = entry) sends Motaro (18h) to
  motaro_table FFB13E30 and Shao Kahn (19h) to kahn_table FFB13BD0. Entries
  0-9 are reaction overrides (hit_react_begin's A6 via FFAEBBD0; Kahn turns
  some off with kahn_no_override), 10h think (motaro_think FFB14090,
  kahn_think FFB15400), 11h boss_finish, 12h FFB5FB90's (anim 3001Eh).
  Kahn's moves named from their code and the run (kahn_charge, kahn_leap,
  kahn_attack_0/1/2, kahn_projectile = move_table_3 1Dh); Motaro's projectile is
  1Fh; boss_wait.
- move_slide (FFA54820): move_table_2 10h/15h, LP+BL+LK for Sub-Zero, Reptile,
  classic Sub-Zero (faster); the CPU used it in the tower.
- Blood drops: blood_drop_create(2) / _proc(_flip), palettes by character
  (cyborgs and 0Bh/13h/19h differ); 3+ per uppercut-type hit.
- tower_screen / tower_climb (FFA826A0): snapshots at frames 6960-7040 show the
  portrait moving up the stone tower; cpu_level indexes the tower table
  FFA82F70, so cpu_level is the tower pick.
- Reactions seen on P1 in the boss fights: react_0C (507h), react_63/65/67
  (reaction_table indexes); process_idle (FF9B8550).
- Named 389 -> 410 of 4201. Listing unchanged (53353, 21 unknown jumps).
- Checked: make recomp, 60M unchanged (--cmos; PC=FF805C80 cycles=171054732
  blits=84407, recompiled and interpreted), abcheck 130M with
  two_player_normals identical (97.8%).

## Session 33 (2026-12-05): 2 on 2 and the 8 player tournament
- Mode select ("Select mode of play", game_state 14h) is up as soon as credits
  are in; the stick moves the cursor and START picks the lit box (HP doesn't).
  2 on 2 costs 8 credits, the 8 player tournament 16.
- tools/inputs/two_on_two.txt: "Select your teams" (timer picks: Kitana + Sonya
  vs Nightwolf + Scorpion), partner bars beside the health bars, the next member
  comes in when one falls (and may start on the other side, so P1 walks right
  then left in turns); "Team 1 wins", then the winner plays on 1P vs CPU and
  loses (game over ~23000 frames).
- tools/inputs/tournament.txt: "Tournament Kombat" select, the bracket screen
  ("Ultimate MK3 tournament", 8 slots, timer picks), single-round matches with
  P1's controls on every left-hand fighter, Kitana wins the final; then "the
  lost treasures of Shao Kahn" (cursor parked on the empty last box ignores HP;
  left x3 + HP picks one): Kitana's ending, cast of characters, credits, game
  over (~22000 frames). Holding right works here (one fighter a side); the
  2 on 2 left/right pattern made the final time out.
- Both added to make pcs (1000M each, ~70 s interpreted together). New
  addresses no other trace had: tournament 976, two_on_two 99. flow.py: reached
  42204 -> 43196, listing 53353 -> 53356, unknown register jumps 21 -> 19.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%), abcheck 300M tournament.txt
  identical (97.5%).
- Next: name the tournament code (bracket screen, treasure select, the
  per-character endings, cast/credits) from build/pcs/tournament.pcs.

## Session 34 (2026-12-05): run --bot --tower N, all four towers traced
- Every earlier bot run took the leftmost tower (Novice: 6 fights + Motaro +
  Kahn). `--tower N` (bot.rs): on choose your destiny (game_state 0Dh) the bot
  waits 40 frames, presses right N times (6 frames every 20), then HP as
  before; N = 0 keeps the old behaviour exactly. cpu_level follows the cursor
  (watched: 0 -> N at frame 2558 + 20(N-1), FFA822F0), snapshots show the
  four towers (taller ones with endurance "E" slots, "MASTER" labels).
- Runs (same frames recompiled and interpreted): Warrior (1) 9 fights, ending
  game_state 0Bh at frame 66696; Master (2) 10 fights, 77646; Grand Master (3)
  11 fights, 85326 (~39K instructions a frame). "forced" time-outs 1/3/2.
  Endurance rounds were not looked at separately (the log names the char at
  the round result only).
- make pcs: bot_tower1-3 (3500M/4000M/4500M interpreted, ~6 min together, each
  goes on into the next game). New addresses: 51 / 82 / 191. flow.py: reached
  43196 -> 43647, listing 53356 -> 53360, unknown register jumps 19 -> 18.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 35 (2026-12-05): the tournament, treasures, ending, credits
- Method: tournament.pcs minus every other trace (976 addresses), grouped by
  function; `--at` on the top 45 plus `--watch` game_state (interpreted,
  build/tmp/tat.log), then `--snap --every 10` (recompiled, same frames) to
  see each screen.
- Timeline (frames): mode select 711-1198, tournament_select 1198, bracket
  4106 (game_state 0Dh, the same as choose your destiny), matches from 4394
  (tournament_match A10 = 0..6, one per match; tournament_first_wins after
  each), tournament_winner 13992, treasures 14056, ending 14691, cast 16652,
  design team 18441, credits pages 19493.
- tournament_chars (1063000, word per slot; picks alternate P1/P2),
  tournament_results (1063100), tournament_matches (FF80BE70: slot pairs).
- game_won (FF991550): treasures, then cast_of_characters, design_team,
  credits_pages; reached from tournament_winner (and the Kahn win path above
  it). treasure_chosen switches on the index (0Bh entries); 0 = ending.
- Named 410 -> 431 of 4201.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).
- Next: the other treasures (treasure_chosen's entries 1-0Ah: FF972390,
  FF972810, ...; pick them with the tournament script's left presses), the
  2 on 2 code (two_on_two.pcs, 99 new addresses), mode_select's handlers
  (FFA626D0 cursor, FFA675D0 start).

## Session 36 (2026-12-05): all treasures, the secret EJB menu
- The tournament script's right+HP hold (to 14096) already moves the treasure
  cursor to box 3 when the screen opens (14056); its three left presses take
  it back to 0. Max box: table FF974AB0 by cpu_level (3/6/9/0Ah), 0Bh after
  a tournament. Titles: long table FF971040.
- `make treasures` (~4 min): tournament.txt to 14100, then left/right presses
  to box N = 1..0Bh and HP, one 1200M run each -> build/pcs/treasures.*.
  All 11 handlers reached (checked per run with the pcs).
- Named: treasure_ohcanep (hidden_realm shooter), treasure_ermac/noob (char
  14h/17h, cpu_skill 9), treasure_random (random(0Bh)-1 over a 12-entry
  table: the babality demo, its last entry, is never picked), fatality/
  animality/friendship/babality demos, demo_show/demo_title/demo_play,
  supreme_demo (11 demos), the three endurances (endurance_set/_next lists).
- Found the secret "Ultimate EJB menu, Revision 1.2": in attract, block
  presses P1 = 0 / P2 = 1 following byte list FFB60930 (00000 1111111111 000
  1 00 11 000 111), each within 10h frames, on an attract page that lasts
  (from frame 2400 with the factory CMOS; a page change at e.g. 1514 kills
  the id-13h tracking process). Items: the test menu's plus credits, enter
  initials, Penacho/Miller game (hidden_realm), enable/disable hiddens (CMOS
  adjustments 1Fh-21h = EDB0h / 0), fatality demonstration (supreme_demo),
  error report test (fatal_lockup 63h). tools/inputs/ejb_menu_N.txt (N = 4,
  5, 6, 7, 9, 10) open them and are in make pcs (300M each).
- Script port gotcha: IN0 holds both sticks + HP/BL/HK (P2 in bits 8-14):
  P2 block is DFFF in the first column, not the second.
- flow.py: reached 43647 -> 45746, unknown register jumps 18 -> 15.
  Named 431 -> 464.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).
- Next: hidden_realm (the shooter, state 12h: play it with a script), the
  2 on 2 code, mode_select's handlers, then the boss/CPU list above.

## Session 37 (2026-12-05): the hidden realm shooter, the VS kombat kodes
- hidden_realm (state 12h) is the Penacho/Miller shooter: two ships (P1 IN0
  bits 2/3 move, 4 fires; P2 bits 10/11/12), 3 lives each, 44 enemies
  (realm_enemies_left). Ends after 708h x 3 frames, when either ship is out
  of lives (realm_lose), or after the last kill (realm_win). Its RAM and ~40
  functions named realm_*. tools/inputs/ejb_menu_6.txt now plays it (both
  ships sweep and fire): 688 -> 816 of 895 instructions. The win path was
  checked with --poke 10B9070=1 (not in a script; 11 addresses).
- Two unreferenced pieces in the shooter: unref_realm_spawner (FFAD1520) and
  unref_realm_burst (FFAD49B0), added as `code` entries (listing 53360 -> 53377).
- Other ways in: match_100_check (FF811E60: two humans, match_count 64h, the
  first round = the 100th VS match) and the VS kode 642468.
- VS kombat kodes: vs_kode_check packs the six icon digits (vs_kode_digits
  1062E10) into a hex long, finds it in the 48-long table FF8172C0 ->
  vs_kode_index -> vs_kode_dispatch -> kode_* handler (each sets a flag or
  starts a process and shows its text with vs_kode_message). tools/kodes.py
  lists them from the ROM; `make kodes` (~6 min) runs two_player_normals with
  each kode poked at frame 2400 (VS screen 2222-2455) and P2's health poked to
  1 at 2700 (the "winner battles" kodes need a round winner: without it
  round_outcome takes case 3 and no battle starts) -> build/pcs/kodes.*
  (+541 addresses). All 48 handlers run; the two explosive kodes only act in
  2 on 2 (1062FF0 = 1).
- Kode battles: kode_battle_setup replaces the VS flow's return
  (trc_FF809CA0) so kode_battle (A0 = 16h Smoke, 17h Noob, 18h Motaro, 19h
  Kahn) runs at the round's end; seen: Kitana vs Motaro.
- randper_proc: a grounded idle fighter morphs (randper_morph) every
  40h..13Fh frames; psycho_proc flashes the powerbars; kode_flags 1062D10.
- flow.py: reached 45746 -> 46322; named 464 -> 538.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).
- Next: the 2 on 2 code (two_on_two.pcs) with the explosive kodes, the
  kombat_kode_entry screen (state 13h), dark_kombat_proc's display hook,
  then the boss/CPU list above.

## Session 38 (2026-12-05): 2 on 2 kombat, explosive kombat
- Method: two_on_two.pcs minus every other trace (332 addresses), grouped by
  function; `--at` on each plus `--watch` game_state, play_mode and the team
  variables (build/tmp/22.log).
- play_mode (1062FF0): 0 normal, 1 2 on 2, 2 tournament (set by mode_select,
  whose table FFA67240 calls mode_pick_normal/_2on2/_tournament with the old
  mode for the credit bookkeeping). round_num (1062290): +1 per round_setup.
- Team select (team_select, four team_picker processes ids Bh-Eh): p1_char/
  p2_char = team 1, p1_partner/p2_partner (1060980/1060990) = team 2.
  two_on_two_start (by round_num) saves all four and sorts them:
  team_round_first (round 1/3: the firsts fight, the seconds are partners),
  team_round_second (round 2: the seconds start).
- When a fighter falls, round_outcome's A11 goes to team_fighter_down ->
  team_next_p1/_p2: partner_enter (new fighter from the far edge, process 26h
  partner_entry_proc: palette swap if same char, name call, jump in;
  partner_landed takes over the side's slots), partner_wait, fight on. A side
  whose partner is already in (proc +210h bit 8) loses the round:
  team_round_over restores the chars. partners_intro shows both partners at
  the round intro (they walk off: partner_exit_left/_right). winner_text
  gives the team text in 2 on 2. p1/p2_rounds_won (1062310/1062320) count
  every round; p1/p2_match_wins (10622F0/1062300) are the number under a
  human side's bar.
- After the continue screen: continue_done (streak_initials_check ->
  enter_initials; play_mode cleared; after a 2 on 2 both sides join again
  and the fighter select comes back).
- Explosive kombat: the kodes 227227 / 022220 poked on the 2 on 2 VS screen
  (frame 4150; kode_flags is cleared by every round_setup, so poking the
  flag itself does not stick, the kode handler sets it again each round).
  partner_enter then gives the beaten fighter explosive_tagout (misc proc
  33h misc_explode: sounds, shake, body parts). make pcs: two_on_two_expl,
  two_on_two_expl2 (KODE_227227 / KODE_022220 in the Makefile; +55 addresses).
- Named 538 -> 567. flow: 15 unknown register jumps, problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).
- Next: the boss/CPU list above.

## Session 38b (2026-12-05): the ultimate kombat kode screen, dark kombat
- kombat_kode_entry (state 13h) comes after game over (game_over_kode) while
  any of Mileena / Ermac / Classic Sub-Zero is locked (mileena_check ...):
  "ENTER AN ULTIMATE KOMBAT KODE", one 10-digit row per locked hidden.
  Digits 1-5 are P1's HP LP BL LK HK, 6-10 P2's: a press adds 1 (up held:
  -1), wrapping. The codes are in kombat_kodes (FF836CD0, digit + position,
  addressed as B00BDEEh + F482AEE2h): Mileena 2226422264, Ermac 1234444321,
  Classic Sub-Zero 8183581835. A match sets the unlock flag and CMOS
  adjustment (1Fh-21h = EDB0h), shows "FROM THIS POINT ON.... I AM AT YOUR
  CONTROL" with the fighter, then attract.
- tools/inputs/kode_entry_{mileena,ermac,classic_subzero}.txt: coin_start.txt
  (game over, the screen at 7058, entry 7070-7641), then the code; each
  unlocks its character at 7641 (checked with --watch). In make pcs (500M
  each): +95 addresses (the reveal).
- Also named lp/hk/lk/rn_press_frame (from button_frame_ptrs).
- Dark kombat (kode 688422, checked with --snap): dark_on clears world_layers
  (105D830, the world's display list: stage and fighters vanish, the HUD
  stays) and sets frame_hook (105D850) to dark_scroll, which keeps the saved
  layers moving; dark_flash (1062FC0 = 18h) lights it for 18h frames.
- Also: two_on_two_title, round_end_jump's table (round_end_p1_won/_p2_won,
  round_end_finish_him; FFB5D270 was it, seen in 2 on 2's finish-him).
- Named 567 -> 585. flow: 15 unknown register jumps, problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).
- Next: the boss/CPU list in "Start here" (Motaro's moves, boss reaction
  overrides, ...).

## Session 39 (2026-12-05): the boss moves, CPU movement helpers
- Method: run --bot (4500M interpreted, UMK3_BOTLOG=1) with --at on every
  boss routine (build/tmp/boss.log); the Motaro fight starts at 40850.
- Motaro: motaro_think -> motaro_close (x_distance < A0h: cpu_walk_to D0h,
  then 48h, then boss_close_attack) or the far branch by cpu_level
  (motaro_far_table: novice 10% / warrior 33% / master 50% projectile, else
  boss_teleport or boss_leap_at). Cornered and stunned opponent:
  boss_taunt (30%) or cpu_back_off. boss_mid_attack (anim 14h, attack 3)
  then boss_leap / boss_hop_back. boss_grab: three hits then a throw.
- boss_finish renamed boss_close_attack (entry 11h is also the finish-him
  move, but motaro_close goes through it every exchange).
- Boss reaction overrides: the reactions pass A6 = 1-9 (list in
  boss_react_hit's note); boss_react_hit = override 0/1.
- CPU helpers: edge_distances / room_ahead / room_behind / back_to_edge,
  walk_fwd/back_params, cpu_walk_to / cpu_run_to / cpu_run_until /
  cpu_walk_back_to, cpu_stance_wait, cpu_turn, cpu_return, cpu_level_word/
  _long, char_sound_random.
- Named 585 -> 621. flow: 15 unknown register jumps, problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).
- Next: the rest of item 1 (bot-run leftovers), then item 2, the CPU
  opponent: cpu_think's branches use the helpers named here.

## Session 40 (2026-12-05): bot-run leftovers, cpu_think's layout
- Leftovers from item 1: gradient_backdrop (FF98E940), health_outcome /
  round_decide (FF80DD20 / FF80F4F0), FFABBBB0 / FFABC930 (named
  sheeva_stomp_*, wrong: renamed throw_leap / _land in session 41), subzero_iceball /
  _hit (move_table_3 0Ch, Sub-Zero's projectile per cpu_projectile_ids;
  from the code, the hit side not looked at on screen).
- Correction while doing it: the stubs at FF9D74xx-79xx go to
  move_dispatch_2 (FF9D79C0), the ones ending at FF9D8100 to _3.
- cpu_think: crouching -> cpu_stand_up, opponent stunned -> cpu_punish,
  back to the edge -> cpu_cornered, then x_distance bands cpu_close (< 45h),
  cpu_near (< 78h), cpu_mid (< F0h), cpu_far, each a random list of verbs:
  cpu_walk_in / _run_in / _jump_in / _jump_far / cpu_projectile (per-char
  move_table_3 index) / cpu_special_2 (per-char move_table_2 index) /
  cpu_step_in / close attacks FFB25C90, FFB25DA0, FFB25B80 (they call the
  player's own move routines, e.g. FF9F2650, FF9F22F0, FFAB6160).
  cpu_chance = random_permille from a 10-word table by cpu_skill.
- Named 621 -> 635 (some new names are labels inside cpu_think, not counted).
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).
- Next: the close attacks (FFB25C90 / 25DA0 / 25B80 -> FF9F2650 sweep?,
  FF9F22F0, FFAB6160 char_jump), FFB25720 (skill <= 4 with 1062AD0),
  FFB39430 (opponent Kano + an input bit), FFB2E320 (opponent 11h/12h/14h
  ...), cpu_react's handlers (FFB2BBF0).

## Session 41 (2026-12-05): CPU close attacks, cpu_react's table
- Correction: FFABBBB0 / FFABC930 are not Sheeva's stomp (her B D B +HK run
  from build/specials never reaches them); they are a throw from
  throw_table (FFAB64C0, per char; entry 8 = FFABBB10): throw_leap carries
  the victim up and throw_leap_land slams it (action 62Eh, 1Ah damage).
- Close attacks: cpu_close_punch / _kick / _throw pick between the player's
  own close_hp (attack 0Fh, action 10Ah: HP within 4Ah of a grounded
  opponent), close_kick (attack 0Eh, action 109h; make attacks labels 0Eh
  "F+LK", which may be this), throw, or cpu_lp / cpu_hp vs an airborne one.
- cpu_react's table (FFB2BF20): char -> list per action >> 8 -> handler per
  action & FFh. List lengths are the gap to the next list (walking until a
  zero over-runs into the next one). Chars 0-12h share one set; Motaro and
  Kahn have their own. Named the handlers for the normals (cpu_vs_hp, _lp,
  _hk, _lk, _sweep, _crouch_attack, _close_attack), cpu_vs_jump_in (308h),
  and the bosses' catch-alls. The script: tools/cpu_react.py (session 41b).
- Named 635 -> 653. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).
- Next: cpu_react's 0xx / 2xx / 6xx handlers (needs the action list: which
  action is which move; --watch the opponent's +1F0h in make specials runs
  would give 6xxh per special), then item 3 of "Start here".

## Session 41b (2026-12-05): the opponent actions of the specials, cpu_react's answers
- Reran the make specials fights (build/specials/??_??.txt, same pokes,
  --recomp) with --watch 1073BA0 (P1's action, proc 10739B0 + 1F0h): logs
  in build/tmp/act, per-move action lists in build/tmp/move_actions.txt.
  Projectiles set 0xxh (then 604h after the throw), other specials 2xxh or
  1xxh (e.g. 207h: Sonya F B HP and Kitana D B HP; 118h: Sheeva B D B HK).
- Joined with tools/cpu_react.py: cpu_vs_projectile answers most
  projectiles; 34 other handlers answer one character's special each,
  named cpu_vs_<char>_<input> (move names not checked).
- Named 653 -> 686. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).
- Next: what each answer does (they call the cpu_* verbs), the 0xx/5xx
  handlers that no special reached, then item 3 of "Start here".

## Session 42 (2026-12-05): the most-called unnamed helpers
- Item 3: named the top of the unnamed functions by call count (flow.funcs
  column 4): object/process helpers (obj_kill_id / _class,
  proc_obj_create, obj_create_parts, obj_insert_list), frame_task_on / _off
  (105D820 turns the per-frame FF8049B0 call on), throw pieces
  (throw_begin, throw_anim, throw_sound_3 / _4), cmos_stat_add / _inc (A0 =
  audit counter), cpu_wait_until (the CPU's wait loop around cpu_react),
  move_begin(_action)_flip, set_side_handler (10609F0 / 10615A0), and
  small stubs.
- Still unnamed near the top: FFB71630 (an MMFM A8 restore, 38 calls: the
  register restore of a save routine near FFB71600), FFB397A0 / FFB397C0
  (cpu_vs_hp's distance table walk), FFB291E0 (C if the opponent is a
  boss), FF9B2370 (small image object at FF9B24D0), FFA4E420.
- Named 686 -> 715. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 43 (2026-12-05): text blocks, more top helpers
- FFB71630 (38 calls) is text_block_load: A8 points at a ROM block of
  longs loaded into A11 (font, e.g. FFB641F0), A10, A9 (position), A5
  (colour), A1 (draw routine) and A0; the string follows (FF992A60:
  "SHAO KAHN IS NO MORE"). text_block_print = load + text_print;
  text_block_next steps to the next block after a string. The draw
  routines text_draw_0 / _1 / _2 differ only in A14 = 0 / 1 / 2 (probably
  the layout, not checked). text_style_a-d print the string at A8 in a
  fixed style block; text_width sums a string's character widths.
- Also: opp_is_boss, opp_hit_count, opp_set_idle, obj_set_image(_keep),
  sound_send_clear, sound_3A, shake_6_6.
- Still unnamed near the top: FFB397A0 (cpu_vs_hp's distance table walk),
  FF9B2370, FFA4E420, FFA27460 (1062140 = 500h), FF947900 (process 7 per
  index from FF9501F0).
- Named 715 -> 738. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 44 (2026-12-05): hit history, the CPU's answer pick
- hit_history_p1 / _p2 (1062330 / 1062390): per side, the last 6 actions
  that hit it, newest first; react_common shifts in proc +360h. Seen with
  a --bot run watching 1062330.. (two_player_normals never writes it).
- cpu_answer_pick (FFB397A0, 35 calls from the cpu_vs_* handlers): the
  CALLR is followed by two longs, a normal and a stronger answer. The
  stronger one when the opponent's move has hit this fighter at least
  FFB39C30[cpu_skill] times of the last 6 (3 at low skill down to 1), or
  by chance; else maybe the normal one, else cpu_react_resume (go back to
  what the CPU was doing). So the CPU gets harder on a move you repeat.
- Named 738 -> 747. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 45 (2026-12-05): push-off timer, more top helpers
- push_off_timer (1062140): while nonzero, fighter_push_proc (FF96EBE0,
  run every frame) does not push the fighters apart; it counts it down.
  Set to 3 / 40h / 500h (finishers) by push_off_3 / _40 / _500.
- Also: stand_on_floor (per-char height table FFB05190), crouch_begin,
  anim_play_action, obj_list_free, hud_show / hud_hide, attached_obj_create,
  opp_process_set_entry, screen_flash (105D7E0 is copied each frame to
  palette RAM 18803F0; flash not seen on screen), stubs.
- Still unnamed near the top: FF9B2370 (image object FF9B24D0, A0 colour
  word, A3 position: kode screen boxes), FFA4E420, FF947900, FF94B110,
  FFB28580 / FFB285D0.
- Named 747 -> 767. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 46 (2026-12-05): more top helpers
- Named from the call-count list: align_nudge, opp_sound_group,
  obj_create_at, opp_to_me / opp_to_me_flip, move_begin_air (no
  set_on_ground), action_604, palette_temp (proc +210h bit 5 makes
  fighter_palette restore it), obj_insert_list1, opp_char_anim,
  attack_desc_save, text_print_2, stubs.
- Seen but not named: FFB583F0 / FFB584A0 / FFB58040 / FFB580D0 (random
  pick of inline sound pairs), FF9AF790 (restarts process 6 at FF94B540),
  FFB6BD10 (before a "THIS IS MORTAL KOMBAT ... COPYRIGHT" string),
  FFB95480, FFB81D20, FFBB8270 (adj_get 1).
- Named 767 -> 783. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 47 (2026-12-05): more helpers
- Named: draw_in_front (z 4Fh / 50h), opp_nudge, opp_height,
  char_anim_play / char_anim_alt_play, proc6_start / proc6_stop (renamed
  camera_follow / camera_stop in session 49), blood_drop_spawn,
  cpu_wait_until_2, char_sound_half / sound_call_half (two ids in A0,
  picked by B2), cmos_page_c0, nop_a0 (push/pop only), stubs.
- Seen, not named: FFB583F0 (random of 4 sound entries; called after the
  voice of every normal attack, so probably the swing sound - not heard),
  FFB584A0 / FFB58040 / FFB580D0 / FFB57F60 (other random sound picks),
  FFB72F90 (video reset, frame task on), FF9A2560, FFA16C70.
- Named 783 -> 799. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 48 (2026-12-05): more helpers
- Named: display_start_effc / _fffc (TMS34010 DPYSTRT, C0000090),
  side_health, char_anim_step, opp_sound_group_9, sound_2_shake,
  adj_verify, dip_check_nop (reads DIP bit 15, uses nothing), attack_sound
  (FFB583F0: random of 4, after every normal attack's voice; probably the
  swing, not heard), stubs.
- Named 799 -> 810. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 49 (2026-12-05): camera follow, block
- Process 6 is the camera (camera_proc). camera_follow (was proc6_start)
  replaces it with camera_follow_proc, which scrolls until A8's x is near
  the view centre (scroll_x_px + C7h); finishers use it. camera_stop (was
  proc6_stop) kills it; camera_kill also kills process 103h;
  camera_scroll_to (named camera_set_2e0 at first) scrolls to the x in A9.
- block_begin: action 700h is block (set at the BL press in the make
  specials runs, e.g. 0C_07 frame 2621).
- Also draw_behind, copy_pos_nudge, cpu_answer_maybe, stubs.
- Named 810 -> 820. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%), after all renames.

## Session 50 (2026-12-05): human Smoke code, camera scroll, jump / land
- camera_scroll_to (was camera_set_2e0) / camera_scroll_proc: the camera
  steps scroll_x_px toward the x in A9.
- Human Smoke: smoke_round_start (per-char hook, table FF8270B0) starts
  process 2Ah human_smoke_hold for Smoke (Eh) when proc +210h bit 0 is set.
  It checks the inputs each frame for 20h frames: left (P1) + HP + HK +
  BL + RN held and LP / LK not (mask 70074h); then, if 1062150 = 0,
  human_smoke_morph makes the fighter char 16h (sounds 81h / 36h,
  char_palette_set). Run in session 51: tools/inputs/human_smoke.txt
  (picks Smoke, holds the buttons over frames 2200-2700; 170M steps
  interpreted) - P1's char (player struct +90h, 1060A30) goes 0Eh -> 16h
  at frame 2505, and the snapshots show human Smoke. The hook table is
  FF826F30 (char_round_hook), not FF8270B0. The P2 mask is 707800h / 407800h.
- jump_up_begin (action 30Ah), land_begin (304h), opp_yvel, blood_drops,
  process_create_same, char_palette_set, a stub.
- Named 820 -> 831. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 51 (2026-12-05): human Smoke run
- Ran the human Smoke code (see session 50): new input script
  tools/inputs/human_smoke.txt. Smoke (0Eh) becomes human Smoke (16h) at
  frame 2505; snapshots at 2460 / 2580 show the change. Note: a specials
  fight needs ~170M steps to get past frame 2500 (120M stops near 2300).
- char_round_hook (FF826ED0): the per-char round-start table FF826F30
  (Shang 0Ch shang_round_start, Smoke / human Smoke smoke_round_start),
  called from human_fighter_proc (which sets proc +210h bit 0, the bit
  smoke_round_start checks), cpu_fighter_proc and partner_landed.
- Named 831 -> 833. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 52 (2026-12-05): Shang's flag, morph timeout
- shang_round_start sets proc +210h bit 9: this fighter is Shang Tsung,
  kept while he is morphed. is_shang tests it; round_winner_char2 reports
  a morphed Shang as Shang (0Ch).
- morph_timeout: a morphed Shang turns back (morph_back, action 401h) 200h
  frames after the morph (morph_frame_p1, 1062B40, stamped by shang_morph).
  Seen in make specials' 0C_06 (D D F +LP, morph to Mileena) with
  230M steps: char 0Ch -> 12h at frame 2650, back to 0Ch at 3162.
- Named 833 -> 837. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 53 (2026-12-05): frame task, layer scrolling
- New way to pick targets: build/tmp/allpcs.txt (all build/pcs/*.pcs,
  sorted -u) grouped by function (build/tmp/group.py) ranks unnamed
  functions by how much of their code ran. Top unnamed then: FFBBEF00,
  FFB9EC00, FF94CE50, FFB6C830, FFB6E250 (text), FFA0FAB0, FFA9EDA0.
- frame_task (FF8049B0, the frame_task_enable routine): frame_hook,
  fighter_clamp_x on both fighters, then 9 speed longs (105D8B0..105D9B0)
  are added to 9 positions (105D9D0..105DAD0, the last is scroll_x):
  layer_xvel / layer_x for the 8 background layers, scroll_xvel; then
  scroll_yvel to scroll_y (105D870 / 105D890), FF8067B0, world_layers.
  camera_speeds_clear's note updated (it stops all of them).
- fighter_shadow (FF801480, flags bit 4), blit_wait (FF803770).
- Named 837 -> 840 (plus 5 variables). flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 54 (2026-12-05): level change, PIC serial
- The uppercut through to the next level: on stage 0, 6 or 0Ch the
  uppercut reaction (FFADF0D0) calls level_change_start, which starts
  process 110h level_change_proc with the next stage in A7 (0 -> 1,
  6 -> 4, 0Ch -> 0Dh). Seen in a 4000M --bot --tower 2 run (recomp,
  ~4.5 minutes): uppercut at frame 8325, stage 0Ch -> 0Dh at 8380.
- pic_read_serial (FFBBEF00): boot reads 16 bytes from the security PIC
  into 10BAC60 and decodes them (not followed further).
- diag_ram_clear, text_draw_18001.
- Named 840 -> 845. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 55 (2026-12-05): every character's fatality entries
- move_fatality_a / _b jump through per-char tables FF9F8760 / FF9F8A60.
  Named all 43 entries <char>_fatality_a / _b (a / b = which table, not
  checked against the in-game fatality order). Shared entries: human
  Smoke's b is Ermac's; human Smoke a, Noob a / b and classic Sub-Zero b
  go to fatality_shared (FFB29EE0 -> FFB2AD00).
- Found from the executed-code ranking: FFA0FAB0 (100 addresses run in
  make finishers) is jax_fatality_b_body, the code after fatality_begin
  (fatality_begin returns to its caller's next instruction).
- Named 845 -> 889. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 56 (2026-12-05): fatality inputs
- Each <char>_fatality_a / _b now notes its input, from build/finishers/
  *.moves (column 2 is the action: FF9F8640 = a, FF9F86D0 = b). Jade has
  two b inputs. 39 of the entries ran in make finishers; the ones that did
  not are Ermac's, Mileena's, classic Sub-Zero's and fatality_shared (make
  finishers has no runs for those characters).
- shadow_trail_proc (FFB519B0, misc proc 1): the trail of shadow copies
  behind a moving fighter (Kahn's charge and leap, FFA5D640); read, not
  seen on screen (seen in session 57).
- Named 889 -> 890. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 57 (2026-12-05): shadow trail seen, move_dispatch_2 handlers
- shadow_trail_proc seen: build/specials/03_04.txt (Nightwolf F F +LK,
  160M steps, --snap every 4 frames) shows green copies behind Nightwolf
  at frames 2640-2648. FFA5D640 is nightwolf_charge (action 214h).
- move_dispatch_2's handlers matched to make specials inputs: a stub
  "MOVK/MOVI n,A0; JR FF9D79C0" picks move_table_2 entry n (script in
  this session, ~30 lines: decode each build/specials/*.moves stub from
  the flow listing). Named 12 by character and input, among them
  sheeva_stomp (FFA55000, B D B +HK, action 118h): her real stomp, which
  session 40 had looked for. Stubs that reach the table another way
  (e.g. Sektor's F F +LK) were not decoded.
- Named 890 -> 903. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 58 (2026-12-05): every make specials handler named
- tools/special_stubs.py decodes each make specials stub (MOVK / MOVI /
  CLR A0, then JR to FF9D74A0 / FF9D79C0 / FF9D8100 = move_dispatch_1 /
  2 / 3) to its table entry; with build/tmp/move_actions.txt present it
  adds the actions seen. 40 handlers named <char>_<input> (e.g.
  kano_db_hplk = Kano's projectile, move_table_3 0; scorpion_bb_lp and
  smoke_bb_lp both set action 1Dh). Not covered: Shang's morph stubs
  (shang_morph), the inline-sequence stubs (MOVI n,A0; MOVI x,A1;
  MOVI table,A11) and the throw stub.
- Named 903 -> 943. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 59 (2026-12-05): the inline-check specials
- tools/special_stubs.py now also follows the stubs that check the input
  inline (MOVI A0 / A1 / A11 table, CALLR match_input_seq, then extra
  checks) to the A7 stub they load, and from there to the table entry.
  11 more handlers named, among them sonya_bbd_hk, sindel_bbf_hk,
  kunglao_du, kunglao_ud_hk, cyrax_fd_bl, sektor_fdb_hp, subzero_df_hp
  (move_table_3 5; subzero_iceball from session 40 is entry 0Ch, which
  no make specials input reached).
- Still not covered: Shang's morph stubs (all go to shang_morph) and the
  throw stub.
- Named 943 -> 954. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 60 (2026-12-05): Sub-Zero's LP list, index fix
- Sub-Zero's LP handler (subzero_lp) is "custom code" to moves.py: it
  first runs subzero_slide_check (LP+BL+LK held -> move_slide), then scans
  the list FF9E52B0, which moves.py did not read, so make specials never
  tried it. Entries: D B +LP (stub FF9D7550 -> move_table_2 4,
  subzero_db_lp, action 202h) and D F +LP (stub FF9D7B70 -> move_table_3
  0Ch = subzero_iceball, action 1Ah). Both seen with edited copies of
  build/specials/04_00.txt; the D F +LP one is kept as
  tools/inputs/subzero_iceball.txt. So session 40's subzero_iceball is
  right. The slide test input only blocked (not seen).
- Fix: session 57's move_table_2 indices were decimal; now hex like
  session 58's (e.g. jade_df_lk 18h, sheeva_stomp 14h).
- (Done in session 61: tools/moves.py reads that list.)
- Named 954 -> 956. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 61 (2026-12-05): moves.py reads Sub-Zero's LP list
- tools/moves.py: a handler "CALLR check; MOVI list,A14" (no JRC) is now
  read as its list (Sub-Zero's LP, after subzero_slide_check). The only
  change in build/umk3_l12.moves.txt: Sub-Zero's LP list with D B +LP and
  D F +LP. No other custom-code handler loads a list (checked all).
- make specials rerun (~4 minutes): build/specials now has 04_01 D B +LP
  and 04_02 D F +LP (later Sub-Zero runs renumbered); the report says both
  ran, D F +LP attack 13h. build/pcs/specials.* updated. (build/tmp/move_actions.txt was refreshed in
  session 62.)
- No symbol changes (956).

## Session 62 (2026-12-05): action list refreshed, tools/move_actions.py
- Reran the --watch 1073BA0 loop over all 111 make specials runs (~3
  minutes on 8 cores) and kept the parser as tools/move_actions.py (its
  docstring has the loop). build/tmp/move_actions.txt is current again;
  Sub-Zero: D F +HP 6, D B +LP 202h 304h, D F +LP 1Ah.
- So cpu_vs_projectile also answers Sub-Zero's iceball (1Ah), and
  FFB34F90 (the answer to 202h) is cpu_vs_subzero_dblp.
- The executed-code ranking's next entries (FF98C1E0, FF9AB260,
  FFA575F0, FF81BA30, FFA9EDA0) are continuations inside larger routines;
  they need the routine read as a whole.
- Named 956 -> 957. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 63 (2026-12-05): kode entry loop, fade
- kombat_kode_entry's pieces: kode_entry_rows (a digit row per locked
  hidden), kode_entry_loop (FF98C1E0: digits each frame while
  kode_entry_timer lives, then kode_digits_match per row), kode_unlock
  (CMOS slot 1Fh / 20h / 21h = EDB0h, sound 24CCh).
- fade_in_screen (FF96C630) / fade_proc: 105D7E0 (the backdrop colour
  word, see screen_flash) stepped over 20h frames.
- FF9AB260 is a continuation inside credits_screen ("PLAYER 2 / PREPARE
  FOR YOUR NEXT CHALLENGE", "START BUTTON RESETS TIMER"); left unnamed.
- Named 957 -> 961. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 64 (2026-12-05): switch events, Liu Kang's held LK
- Switch changes are queued (105B970 read pointer, up to 105BB10) and the
  loop at FF818C50 makes a process per event from switch_event_table
  (FF819430: word process id, long routine).
- Buttons and the stick: 32 stubs <side>_<press|release>_<button>
  (p1_press_hp ... p2_release_lk; stick events are press_up/down/left/
  right) set A0 button, A1 ring, A2 side, A3 press, into button_event
  (FF81BAF0): button_gate_p1/p2 (on only in game_state 2 with the player
  playing; in kode entry 13h or game_state 9 it only sets the button's
  word for kode_entry_loop), input_hist_push, then on a press the side's
  handler table (player +50h, set_side_handler) and the press-frame
  words, then the char's button_press_moves / button_release_moves
  handler. p1_press_bl / p2_press_bl check ejb_code_p1/p2 first in
  attract.
- liukang_lk_hold FFA57360 (^LK after LK held 80h+ frames, move_table_2
  0Dh, action 20Dh) and its air routine liukang_lk_hold_air FFA575F0
  (ranked high from the CPU Liu Kang in attract_long / bot_tower3).
- Named 961 -> 997. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 65 (2026-12-05): the spear
- FFA9EDA0 (ranked 2nd) is Scorpion's spear process: spear_proc
  (spear_proc_smoke for Smoke, offset -48h, 15h), its loop spear_fly
  (rope length, hit check FFAB5AF0 with 14h, off-screen check FFAB5860)
  and spear_pull (the thrower's action 11Ah after a hit; in the make
  specials action list for both B B +LP runs).
- FFAB5AF0 / FFAB5860 left unnamed (shared projectile helpers; read them
  with the other projectiles).
- FF967250 (ranked 4th) is inside the background tile drawing around
  FF9669A0; not read yet.
- Named 997 -> 1000. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 66 (2026-12-05): projectile helpers, Jade's glow
- projectile_hit (FFAB5AF0) / projectile_hit_box (FFAB5F70): no hit if
  opp_is_motaro (char 18h) or opp_jade_glow (Jade with a process 11Fh
  holding her obj at +C0h), else attack_check / attack_check_box.
  obj_offscreen (FFAB5860), projectile_end (FFAB51E0).
- jade_glow_proc FFAC0970: process 11Fh from jade_bf_hk (B F +HK), 0Ah
  palette flashes. Seen created at frame 2630 of make specials 10_03 (the
  projectile miss itself not seen: nothing was thrown at her).
- Named 1000 -> 1006. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 67 (2026-12-05): the text formatter
- FFB6E250 (top of the executed-code ranking) is a printf: text_format
  (was text_reset; FFB6E210 clears text_format_depth and falls into it) /
  text_format_nested. Format A8, arguments read from *A6+, output in one of
  5 buffers of 100 bytes (text_format_bufs 10B93F0, depth 10BA390), A8 =
  the result. %[-^+,#0][width][h|l|L] with d u x X b(BCD) c s p; s and p
  recurse. Bytes 1-1Fh are text control codes with 2 / 4 argument bytes
  (table FFB6FEE0); \a..\p insert codes 1-8 with an argument from the
  list, \n = 0Dh new line. Bytes 80h+ expand to text_macro_strings
  (FFB9A410).
- Helpers fmt_* (flags, width, size, getc, next, arg, decimal, hex, bcd),
  num_to_str / hex_to_str (into num_str_buf 10B9210), text_line_width,
  text_justify (A14 1 = centre, 2 = right), font_spacing.
- Named 1006 -> 1023 (plus 5 data symbols). flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 68 (2026-12-05): background streaming
- FF967250 (ranked 3rd) is part of the background block streaming.
  stage_bg_load (FF947900, A11 = stage) runs stage_bg_setup on
  stage_bg_table[stage] (backdrop colour, shake_y, floor_y, the stage's init
  routine, world_layers, module lists) and starts process 7 bg_stream_proc,
  which every 8 frames runs bg_stream: for each of 8 layers
  (bg_layer_table FF947CD0) the window from layer_x / scroll_y, bg_cull
  (objects out of the window freed), bg_modules_spawn -> bg_module_spawn
  (bg_block_search, then bg_block_obj for each block in view whose byte in
  bg_block_flags lacks bit 7). Layer objects live in bg_obj_lists
  (105DB10..105DBF0, just below obj_list0). bg_clear empties it all.
- Seen: two_player_normals frame 911 stage_bg_load from FFA64340, then
  bg_block_obj with A8 stepping through bg_block_flags (1063359...). bg_cull
  freeing nothing there (the view hardly moves); not seen run.
- Named 1023 -> 1034 (plus 3 data symbols). flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 69 (2026-12-05): the MIDWAY PRESENTS picture
- FF802000 / FF802E50 (ranked high) are a decompressor: LZ77 with a 32 KB
  window at 1000000 and canonical Huffman codes for the length and the
  distance's high bits (like PKWARE implode). Its one user is
  midway_presents (attract): bitmap_show(0) decodes bitmap_table's one
  picture (FFE78000) row by row, bottom first, straight into VRAM
  (bitmap_row; bitmap_row_2x doubles it). A coin / service switch while
  decoding sets bitmap_skipped and stops.
- Seen: 60M boot run, midway_presents and bitmap_show at frame 623, rows
  out in frames 624-631; --snap: black at 600, "MIDWAY PRESENTS" at 640.
- Named 1034 -> 1046 (plus 2 data symbols). flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 70 (2026-12-05): the mode select screen
- FFA615C0 / FFA627A0 (ranked high) are mode_select's body:
  mode_select_setup (stage_bg_load(15h); each mode's label in its own
  bg_obj_lists layer; "PLAYER n / JOIN IN" or "PLAYS FREE") and
  mode_select_loop (3C0h frames; left/right move the highlight A11 with
  mode_cursor_move / mode_set_palette; start picks if credits_short_start
  / credits_short_continue allow, then play_mode, cmos_stat_inc(31h +
  mode), mode_pick_<mode>, mode_pick_shake, mode_slide).
- Credits: credits_get (CMOS byte 1401AA0), adjustment 0Bh = credits to
  start, 0Ch = to continue, 12h = free play (no check, "PLAYS FREE").
  credits_line_draw redrawn by mode_credits_watch.
- Seen (two_on_two.txt, 70M): loop from frame 712, cursor +82h at 981,
  pick at 1041, mode_pick_shake at 1042.
- Named 1046 -> 1060. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 71 (2026-12-05): coins and cabinet switches
- FFB96090 (ranked high) is a coin switch handler. switch_event_table's
  IN2 entries (event 80 + bit): coins left (bit 0), right (1), centre (7),
  fourth (8), bill validator (15) -> coin_left/right/center/fourth/bill
  -> coin_switch (slot, adjustment for its coin units, coin_slot_state
  10BA800). coin_debounce (from display_irq) times each pulse: released 4
  frames within 2Bh -> good (2), else 4 / 8. Then coin meters,
  coin_units_add (credits up to adjustment 11h), and in attract the
  credits screen. Also service_credit (bit 6), slam_tilt (bit 3),
  p1_start / p2_start (bits 2 / 5, start_press), test_button (bit 4),
  volume_buttons (bits 11 / 12 -> volume_adjust, "VOLUME ADJUST").
- Seen: two_on_two.txt coins at frames 701, 718, 734, 750 (left), 766
  (right); state 1 -> 2 eight frames later; the first goes through the
  attract branch. test_menu_0.txt: test_button at frame 602.
- Named 1060 -> 1076 (plus 1 data symbol). flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 72 (2026-12-05): the menu loop, number strings
- FFB7FE50 (ranked high) is menu_input: both players' sticks and buttons,
  still-held bits masked; A0 = 0 none, 1 up, 2 down, 3 a button. Used by
  menu_loop (menu_run's screens: the test menu and others), which repeats
  a held direction after Fh frames then every 5, and moves the highlight
  with menu_item_undraw / menu_item_draw. menu_items_draw draws them all.
  Seen in test_menu_1.txt: down = 2 at frame 801, HP = 3 at 821.
- FFBC1250 (5 callers) is num_str_capped: min(A0, A1) -> to_bcd ->
  decimal digits without leading zeros in num_str_buf2 (10BB240).
- Next in the ranking: FF9AB260 (inside credits_screen, see session 63),
  FFA934C0, FFB20D80 (CPU opponent), FFA83190, FFAB0050, FFA18800.
- Named 1076 -> 1083 (plus 1 data symbol). flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 73 (2026-12-05): the VS screen's kode icons
- FFA934C0 (ranked high) is vs_kode_icons: the process that puts the bar
  and the 6 kode icons under the VS screen and, each frame, steps an icon
  for each press of P1 LP / BL / LK and P2 LP / BL / LK (vs_kode_step;
  stick up held: backwards, kode_step_dir), wrapping 0-9, into
  vs_kode_digits (which vs_kode_check reads at the screen's end).
- Seen: two_player_normals has the VS screen from frame 2238 to 2455; with
  P1 LP pressed at 2300 and 2320 and up+LP at 2340 (a scratch copy of the
  input), vs_kode_digits[0] went 0 -> 1 -> 2 -> 1 at 2302 / 2322 / 2342.
- Named 1083 -> 1086 (plus 1 table). flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 74 (2026-12-05): a long naming pass (45 minutes)
- First part: the CPU's round opening, the react_XX reaction entries,
  more moves / combo / CPU helpers from the executed-code ranking. The
  --watch on P1's action (1073BA0) fixed two old names: B+HK is 105h (the
  roundhouse: cpu_vs_sweep -> cpu_vs_roundhouse) and B+LK is 10Dh (sweep);
  crouch LP / HK / LK are 108h / 106h / 107h.
- Then: CMOS counters (cmos_stat_get / _set / _addr / _checksum_ok), the
  credits CMOS block (coin_cmos_checksum ..., credits_set,
  credits_take_start / _continue, credits_text), str_copy, the continue
  countdown (continue_countdown, digits every 96 frames), air throws
  (air_throw_table: Kano, Cyrax, Smoke, Scorpion / human Smoke, Motaro,
  Kahn; never reached in the traces), victory poses (victory_pose_table),
  the picker skipping locked hidden fighters (picker_move_to), the stage
  order (stage_next, stage_index), the palette write queue
  (pal_queue_add / _flush), the run meter (player .D0 run_meter, .120
  run_rest, run_meter_use / _tick), block_count (.388) and
  block_react_begin, the corner push-back (corner_pushback), jump attacks
  (jump_up_kick / jump_kick / jump_punch / jump_attack_air), the CPU's
  hold-range logic (cpu_hold_range ...), mercy_round, diag drawing
  (diag_line / diag_box / diag_fill_rect).
- Seen: human_lp / throw_try at the first LP (2700), round_start_reset
  2455, fight_start 2552; game_vars_reset -> stage_next -> stage 0Ch at
  frame 911; F+RN from 2620 (a scratch input): run_meter 30h -> 0 by 2669,
  run_rest 28h every frame, refill from ~2740; U+HK / UF+HP / UF+HK give
  10Bh / 201h / 200h; block_react_begin in the attract demo (7103, 7113
  ...); cpu_projectile_track each frame 1689-1697 in attract.
- Not runtime-checked: the air throws, the credits/CMOS helpers, diag
  drawing, most fatality-side helpers.
- Named 1086 -> 1400. flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).

## Session 75 (2026-12-05): flow.py continuations + a long naming pass
- tools/flow.py: a process-stack call's return point (GETPC Rn / ADDI N,Rn
  / MOVE Rn,-*A12 / JA x returns to GETPC + N) that a run trace reached
  before the pointer passes is now labelled loc_ (a continuation of the
  caller), not trc_. Functions 4201 -> 3224; the 53377 listed
  instructions and their addresses are unchanged; recompiler blocks the
  same. About 23 old names now sit on such continuations (still labels,
  no longer counted as functions).
- Corrections: the close throws come from throw_table FFAB64C0 (one per
  char; ninja_throw for Scorpion / Reptile / Ermac / classic Sub-Zero);
  FFAB7E00 / FFAB9810 are kano_throw / sonya_throw (were called
  motaro_air_throw / kahn_air_throw: air_throw_table has 24 entries only).
  FFA5F0F0 is kano_cannonball (LK hold-and-release, move_table_2 0), not
  kano_db_hplk. cpu_jump_in duplicate -> FFB24300 cpu_jump_at.
- Tables walked for names: stage_bg_table (stage init per stage; stage
  ids from kode_stage_set's "KOMBAT ZONE" kodes: 0 Subway, 1 Street,
  3 Rooftop, 4 Kahn's Tower, 5 Bridge, 6 Soul Chamber, 7 Bell Tower,
  8 Kombat Temple, 9 Graveyard, 0Ah Pit 3, 0Bh River Kombat, 0Ch
  Scorpion's Lair, 0Dh Kahn's Kave, 0Eh Jade's Desert, 18h Noob's
  "dorfen"), misc_proc_table (spawn_misc_proc kinds: body_explode,
  morph_smoke_puff, level-change debris ...), the blood_effect kinds
  (FFB0E0F0), the hidden fighters' specials by their move-table stubs
  (Mileena, Ermac, classic Sub-Zero), throw_table, the test-menu screens
  (menu_title FFB7CEC0: BOOKKEEPING, HARDWARE INFORMATION, GENERAL SOUNDS),
  attract_demo_table (FFB3A5F0, A0h-bit entries; rain_demo = char 1Ah seen
  on screen), the winning-streak CMOS table (140C000, streak_*,
  streaks_screen, initials entry), the CPU finish-him logic
  (cpu_finish_him, cpu_finisher_pick ...), Kahn's defeat (kahn_beaten,
  kahn_crumble), banners (fight / finish him / finish her, seen with
  --snap), parallax layers (layers_left/right_N, stage_layer_ratios).
- Mechanical names: a process created (process_create with MOVI x,A7)
  from only one named function is named <creator>_pN (numbered by
  address; build/tmp/s75/procs.py, not committed). About 200 such names,
  most inside finishers. They say who starts the process, not what it
  does; rename freely when one is read.
- More tables walked later: cpu_react handlers (cpu_vs_<action>, kahn_vs_ / motaro_vs_),
  the move-list "pre" checks (pre_<char>_<input>), anim_step commands
  (anim_cmd_*, table FF9BA690) and the routines scripts call (ascr_*),
  start_press by game_state, the Sub-Zero ice shower and Cyrax bomb inline
  checks, the danger overlay (danger_proc, seen with --bot --snap),
  fighter_air_wait / projectile_fly_with callbacks (air_cb_* / proj_cb_*),
  display-list routines (dl_*), piece landing kinds (piece_land_*).
  Ermac: D B +LP is the fireball (ermac_db_lp), D B +HP the teleport
  punch, B D B +HK the slam (the first comments had them swapped).
- Named 1500 (after the flow.py change) -> 2255 of 3224 (about 330 of them
  mechanical: _pN processes, cpu_vs_N, pre_*). flow: problems 0.
- Checked: make recomp, 60M unchanged (recompiled and interpreted),
  abcheck 130M two_player_normals identical (97.8%), several times.

## Session 76 (2026-12-05): naming pass finished (2255 -> 3224 of 3224)
- Executed code first (build/tmp/s76/next.sh: unnamed functions the traces
  reached, most-run first), then the untraced sub_, ptr_ and dptr_ ones.
- Tables walked for names: move_dispatch_1/2/3 stubs (do_<handler>, e.g.
  do_kano_cannonball; move_table_2 0Bh and move_table_3 8 have handlers but
  no stub: move2_0B_air, move3_08_proj; session 79: unref_ prefixed), Shang Tsung's morph stubs
  (shang_morph_<char>), the button-press move lists (<char>_<button>,
  <char>_up / _down for the stick), misc_proc_table kinds 07h-32h
  (misc_NN_*; 32h is throw_praise, "OUTSTANDING THROW !"), the cpu_vs_*
  answers (cpu_vs_X_ans), cpu_air_shang's morphs, close_hp_buttons
  conditions, sound_slot_play kinds, round_end_jump case 4, unref_sabotage's
  cases, the EJB cast menu (ejb_cast_<char>), the test menu's item handlers
  (by the item text before each handler: dip_switch_test, cpu_board_test,
  burn_in_test, crosshatch_test, color_bars_test, red/green/blue_screen,
  reset_high_scores ...; text bytes 80h+ are text_macro_strings tokens), the
  adjustment editor (adj_value_up/down, adj_value_clamp, adj_digits_*,
  adj_draw_*), coin handling (coin_in_attract -> coin_attract_start,
  credits_store, coin_units_*), diagnostics (register-only code: diag_*).
- Mechanical name suffixes this session: ptr_ code got <referrer>_proc (a
  process entry), _cb (a callback passed in A6/A10/A11), _opp (run through
  call_as_opponent); cpu answers _ans; per-table entries by index. Guesses
  are marked "..." or "?" in their comments.
- Some "functions" are data the disassembler took for code: stage_next_data,
  throw_praise_data, adj_items_data(2), finish_him/her_frames,
  boss_grab_table, throw_char_table, advisory_text, audit_time_str,
  coin_book_str, diag_text_a, finish_him/her_img.
- Fix: FFB5A350 is the sound board reset pulse (187FF90 30h -> 20h:
  sound_reset_pulse), not a coin counter.
- flow: problems 0. Checked: make recomp, 60M unchanged (recompiled and
  interpreted), abcheck 130M two_player_normals identical (97.8%), several
  times during the session and after the last names.

## Session 77 (2026-12-05): the last register jumps, process names, reactions
- Register jumps 15 -> 0 unknown. tools/jumps_read.txt (read by hand; flow.py
  takes it with the .jumps files: SITE TARGET..., SITE - never taken, SITE ret)
  holds 11 sites: uppercut_camera_proc's CALL A5 (MOVI'd before each path),
  fighter_fall's CALL A6 (all callers clear A6), jax_slam_wall's CALL A10
  (jax_ff_lplk_cb), cpu_walk_turn's CALL A11 (cpu_air_*_cb), initials_end_check,
  menu_screen's yes actions, unref_sabotage_same_char (MOVI + ADDI = fight_start), two
  diagnostic returns (EXGPC SP: the diagnostics use SP as a link register; B6
  saved in RAM). tools/inputs/test_adjust_1..5.txt (in make pcs) pick each game
  adjustment item: test_adjust_menu's JUMP A0 and adj_item_draw's JUMP A0 seen;
  FFDDC5A0 / FFDDC4F0 are custom_mult_menu / custom_pricing_menu (code, were
  called data), snapshots checked. Reached 46624 -> 47320.
- symbols.txt `ADDR NAME data`: flow.py's pointer passes skip ADDR. Used for
  the data blocks session 76 named (finish_him_frames, throw_praise_data ...)
  and two more next to throw_praise_data. Instructions 53377 -> 53170.
- The 190 processes named <creator>_pN got names by what they do (mostly
  fatality / animality / friendship parts: <char>_fat_a_victim, _blood,
  _parts, _explode ...; projectiles <move>_proj; throw victims <throw>_victim;
  stage processes; blood drops). obj_at_a10_plus_proc is uppercut_camera_proc
  (react_uppercut makes it the camera process's entry). Session 76's "yes"
  actions of the test menu's confirm screen: factory_settings_yes,
  bookkeeping_clear_yes, coins_clear_yes, audits_clear_yes,
  high_scores_reset_yes.
- Ports: the emulator's order is IN0 187FF80, IN1 187FF90, DSW 187FFA0, IN2
  187FFB0 (read_dips? -> dsw_read_bits). video_reset, fatality_precheck,
  finisher_precheck lost their "?".
- Reactions: tools/attacks.py now reads past holes in a list (Kano's 11h is 0;
  his specials 12h-15h follow) and prints the kombo strings' own descriptor
  table (combo_descs FFAFE240, indexed by close_hp's step byte): hit reactions
  Eh-17h are kombo hits (react_kombo_10 .. 19). Reactions named by the move
  whose attack gives them (attacks.txt hit column + specials.txt attack ids,
  shared lists matched against every char sharing them): react_<move>.
  Some reaction_table entries share a handler: react_proj_push (2Ah / 32h /
  39h: arrows, fireballs), react_proj_blast (33h / 3Dh: grenades, missiles),
  react_blood_fly_back (1Eh Kano D F +HP+LK / 2Ch), react_unused (37 entries).
  Seen in the attract demo with --at on the reactions and --watch on both
  fighters' +1F0h / +350h: frame 1336 Kano D F +HP+LK (action 117h -> 618h,
  attack 12h) -> reaction 1Eh; frame 1777 react_close_hp (4Eh: attack 0Fh is
  close_hp, the kombo starter), then the kombo hits 13h, 13h, 14h.
- Stage fatalities: make finishers only ran Scorpion's Lair (0Ch, the
  scripted fights' stage). It now also reruns Kano's stage fatality (00_03)
  with stage (1062260) poked at frame 1000 to 0 / 7 / 0Ah (st_00, st_07,
  st_0A; the stage's graphics load from the poked value): the Subway (victim
  onto the tracks, the train: subway_fatality_train, was level_stage_objs),
  the Bell Tower (up through the floors and back down: bell_tower_fatality_cb,
  belltower_debris_*), The Pit 3 (up into the ceiling spikes, the camera
  following: pit3_fatality_camera, was obj_at_a10_plus_proc). Branches named
  stage_fatality_go / _pit3 / _belltower / _subway / _lair. Snapshots checked.
  Reached 47320 -> 48045.
- tools/inputs/diag_menu_1..5.txt (in make pcs, 200M each): DIAGNOSTIC TESTS
  items 1-5 (DIP switch test, CPU board test: scratch RAM then the ROM
  checks on a board picture, sound board test menu -> general test, monitor
  patterns, burn-in). Reached 48045 -> 48467; the diagnostics' B-register
  returns are now seen in runs.
- make specials did not cover Mileena, Ermac and classic Sub-Zero (not in
  specials.py's picker GRID: their slots, row 1 positions 2-4, are stepped over
  while locked). specials.py: HIDDEN = their (right, down) presses; each
  script now has a NN_MM.pokes file (the Makefile reads it): the hidden
  fighters' unlock flags at frame 1150 (before the picker moves) for theirs,
  at 2500 (as before) for the rest. Finisher scripts for them get the same
  early unlock. (Checked: 11_01 picks char 11h.) Ran: Mileena B B D +HK+HP
  (attack 16h), Ermac D B +HP (17h), D B +LP (19h), B D B +HK (1Ah), classic
  Sub-Zero D F +LP (13h), D B +LK (18h); all of Mileena's finishers, Ermac's
  two fatalities and stage fatality, classic Sub-Zero's stage fatality. Not
  run: Mileena F F +LK+HP, classic Sub-Zero's +LP+BL+LK and D D D F +HP.
  Reached 48467 -> 48694.
- Checked: make recomp, 60M unchanged (recompiled and interpreted), abcheck
  130M two_player_normals identical (97.8%).


## Session 78 (2026-12-06): weak names, moves no script did, dead tower code
- Action ids: build/tmp/s78/actset2.py lists every constant written to a
  process's +1F0h (directly, or as A1 to move_begin_action(_flip/_jmp/_jmp2),
  anim_play_action, action_604_sleep, finisher_begin) by function. 0xxh are
  projectiles (ground and air versions differ: Sindel Bh air, Liu Kang 13h/14h
  ground, 15h air, Kitana 1Eh/1Fh, Kabal 16h air), 1xxh/2xxh specials up to
  21Ah, 6xxh their later phases. The cpu_vs_ / motaro_vs_ "slots" for ids
  nothing writes (120h-12Fh, 222h-23Ch, 32xh-33Eh, 36h-3Bh) were misread:
  cpu_react's per-action-byte lists run into each other (all chars share them:
  0xxh FFB2C6C0, 1xxh FFB2CC20 = 0xxh + 2Bh entries, 2xxh FFB2D040 = 1xxh +
  21h, 6xxh FFB2D440 = 2xxh + 20h; Motaro 2xxh = 1xxh + 20h, 6xxh inside the
  2xxh / 3xxh lists), so "cpu_vs_224" was the answer to 604h etc. Renamed by
  their real actions (tools/cpu_react.py already printed them; session 76's
  mechanical names had not used it), e.g. cpu_vs_604,
  cpu_vs_bombed (607h), cpu_vs_jump_attack (200h/201h), cpu_vs_jump_up_attack
  (10Bh/10Ch), cpu_vs_10D / _10E / _110, cpu_vs_kunglao_ud_hk (20Ch),
  motaro_vs_jump_attack / _special / _boss_hit / _60C ... make cpuvs runs
  agree (the human's action at each handler, build/tmp/s78/cvsum.py over
  build/tmp/s78/cv/*.log: 604h -> cpu_vs_604, 618h -> cpu_vs_608_618 ...).
- Renamed by the action they answer: cpu_vs_cyrax_ffhk (Dh),
  cpu_vs_sindel_air_dflk (Bh), cpu_vs_csubzero_dblk (26h), cpu_vs_ermac_bdbhk
  (11Dh) / _end (62Ah), cpu_vs_kitana_air_fan (1Fh), cpu_vs_liukang_air_fireball
  (15h), cpu_vs_throw_leap_land (62Eh), cpu_vs_tele_upper (208h) / _rise
  (622h), cpu_vs_jax_ffhklk_end (62Ch), cpu_vs_jump_kicked (507h, was
  cpu_vs_507; react_0C is react_jump_kick), kahn_vs_liukang_fflp /
  _stryker_bfhp / _sheeva_du_end / _boss_hit; the multi-action ones
  cpu_vs_rising_kick (204/21A), _square_wave (207), _dash_attack
  (205/214/217), _bflk_dash (213/216), _stun_move (10F/11B).
- Reactions by the attacks that give them (attacks.txt hit column = table
  index - 2): react_boss_blood (62h/64h: Motaro attacks 0/3, Kahn 0/1),
  react_motaro_attack_1, react_kahn_attack_2, react_kahn_charge (Kahn 3, 4),
  react_kahn_leap, react_slide (2Fh: attack 10h, move_slide), react_cyrax_fall_kick
  (40h, a guess), react_liukang_lk_hold, react_mileena_ff_air / _bbd_hkhp,
  react_csubzero_db_lk, react_ermac_bdb_hk; force_reaction 0 / 1 are
  react_kano_df_lplk / react_sonya_bbd_hk. Boss overrides named by the
  reaction group that passes them (boss_react_hit's comment): boss_react_dash,
  motaro/kahn_react_tele_upper, _kombo, _knock, _jump_kick, _kombo_10,
  kahn_react_hit, _shadow_kick, _knock_up. fighter_collapse FFB5FB00 (a 2 on
  2 fighter tagged out lands with proc +210h bit 6; many fatality victims end
  there; kahn_collapse / motaro_collapse were *_entry_12).
- The _cb / _opp callbacks: cpu_cond_* (cpu_walk_turn / cpu_wait_until
  conditions), opp_is_left, cyrax_bomb_aim(_half), jax_* ...; misc_proc_table
  effects by their spawner (kunglao_fat_a_fx, kabal_fat_a_spray, ...,
  body_explode_spawner, puff_spawner, mercy_fx, proj_flip_spark,
  robot_dizzy_sparks / robot_sparks: misc 07, Sektor's and Cyrax's entry of
  round_end_finish_him's per-char table while dizzy).
- tools/move_script.py (codes / close modes, see its docstring) writes input
  scripts from make specials' ones; tools/inputs/moves/NAME.txt + NAME.pokes
  are the kept ones, run by make pcs (300M each, build/pcs/moves_NAME.*):
  air specials (sindel_air Bh, kitana_air 1Fh, kabal_air 16h, liukang_air_hp
  15h: Liu Kang's air fireball is F F +HP), held buttons (mileena_sais,
  jax_lk_hold), mileena_fflk (the teleport dive kick), two-player jumps (P2
  stick in IN0 bits 8-11): kano / scorpion / smoke_air_throw (BL near an
  airborne opponent: 504h), jax_backbreaker (403h), cyrax_bl_air (D F +BL on
  the ground, opponent in the air: 209h); close range (walk 90 frames
  first): close_normals, close_crouch (react_crouch_hk/lk/lp, react_uppercut
  seen), close_kano_grab, close_sonya_bbdhk, close_kunglao_fdfrn,
  close_kitana_bbbhp, close_cyrax_bblk; robot_dizzy (P2 poked to Cyrax,
  p2_char 10615E0 = 8 at 2450). Not managed: Sonya / Kitana 207h never hit an
  idle P2 at any range tried; cyrax_hk_vs_607 (HK with LK held on a bombed
  opponent) not triggered.
- specials.py finishers: a kind 0 move whose action is move_fatality_a is a
  fatality (classic Sub-Zero's D D D F +HP, listed as kind 0): make
  finishers now makes it (15_00; the stage fatality becomes 15_01). Seen: he
  grabs, the screen fades to black, the rest is sounds. Its trace was merged
  into build/pcs/finishers.* by hand.
- random_select_proc FFA72890 (was start_side_3_2on2_proc): UP held + START
  in fighter select with the cursor on its starting square: "RANDOM SELECT",
  the cursor hops to a random fighter. tools/inputs/random_select_2on2.txt
  (in make pcs).
- unref_tower_screen FFA704F0 `code`: its first instruction jumps to its own
  return; the body (unref_tower_screen_body, decoded now) is an older tower
  screen / scroll (unref_tower_screen_b, unref_tower_scroll_up/_wait).
- smoke_animality: in the animality table, but no kind 4/5 move in Smoke's
  lists.
- Bosses as P2: p2_char (10615E0) poked to 18h / 19h at 2450 gives an idle
  Motaro / Kahn in a two-player fight (tools/inputs/moves/motaro_*, kahn_*):
  Jax's jump kick -> motaro_react_jump_kick (Kahn: none, kahn_no_override),
  Jax F F +HK+LK -> boss_react_dash, close HP -> boss_react_hit /
  kahn_react_hit, Sektor F F +LK -> motaro/kahn_react_tele_upper. The same
  poke to 8 (Cyrax) gave robot_dizzy.
- 1 player games (move_script.py codes1p / repeat1p: P2's coin and start
  dropped; the fight starts at 2417 against a CPU, here Reptile; the human's
  process is 0106D1A0, action at 106D390; the CPU's 0106B5E0):
  tools/inputs/moves/cpu_sindel, cpu_sonya_sq, cpu_sonya_bbd, cpu_kunglao.
  `make cpuvs` (new, ~6 minutes): every make specials move 12 times against
  the CPU (build/cpuvs, merged into build/pcs/cpuvs.*). Reached 49960 ->
  50229 (that is how the overlapping cpu_react lists above showed up).
- Makefile: `pcs:` depended on `interpbuild/umk3_l12_prog.bin` (a missing
  space since 67110a8), so `make pcs` stopped at once; fixed. make pcs now
  also runs tools/inputs/moves/*.txt (with their .pokes) and
  random_select_2on2.txt; `make cpuvs` is separate (merge into build/pcs).
- New names for the labels the cpuvs traces exposed: cpu_block_after_proj,
  cpu_vs_reptile_bb_ff_any, cpu_sweep_or_block, cpu_block_if_hit.
- CPU bosses: in a 1 player game the game sets p2_char at 2380 (game_state
  7); poking 10615E0=19@2381 (18h for Motaro) makes the CPU opponent Kahn /
  Motaro (the name bar still shows the tower's fighter).
  tools/inputs/moves/cpu_kahn_fb (Liu Kang fireballs -> kahn_vs_0xx); make
  cpuvs now also runs each fighter's first two specials against both CPU
  bosses (build/pcs/cpuvs_motaro.*, cpuvs_kahn.*): motaro_vs_special /
  _normal, kahn_vs_2xx reached. motaro_vs_jump_attack / _60C / _203 /
  _sheeva_du still not.
- End state: 50348 of 53253 reached, 3217 functions all named, problems 0;
  check.sh (60M recompiled = interpreted = PC FF805C80 cycles 171054732
  blits 84407; abcheck 130M two_player_normals identical, 97.8%) passed after
  the last symbol changes.
- Still open: cpu_vs_sindel_air_dflk_ans (the handler runs, its branch does
  not), cyrax_hk_vs_607 / cyrax_fall_loop, smoke_animality, fmt_hex /
  fmt_bcd, the diag_* tests not in diag_menu_N, Motaro's jump-attack and
  Sheeva answers (jump kicks / Sheeva D U against a CPU Motaro).


## Session 79 (2026-12-06): runs for unreached code (reached 50348 -> 51957; executed ~49855 of 53277)
- Picking targets: build/tmp/s79/unr.py [PCS...] ranks functions by unreached
  instructions (all build/**/*.pcs); build/tmp/s79/fn.py NAME [PCS...] prints a
  function with * on unreached lines; build/tmp/s79/mv.sh NAME... runs
  tools/inputs/moves/NAME into build/pcs/moves_NAME.*.
- `run --poke` now also writes CMOS (1400000-145FFFF; the CMOS counters are
  1400000 + n * 60h, a long as 4 bytes, one per word: the low byte at +30h).
- Enter initials (EJB menu item 5): tools/inputs/ejb_menu_5_letters.txt (stick
  every way, three letters end it) and ejb_menu_5_rubout.txt. The grid cursor
  is grid_cursor_loop (was initials_box_proc: edges stop the box, a button
  returns A11), initials_take_letter (was initials_grid_draw), cell 1Ah is the
  rub-out square drawn as '-' (initials_rubout, was initials_end_check: there
  is no END square).
- moves/close_jax_fflplk: Jax's gotcha grab connecting, LP mashed (jax_lp_mash).
- moves/cpu_finish_*: a 1 player game with the human idle; the CPU (Jade)
  wins and cpu_finish_him -> cpu_finisher_pick runs because CMOS counter 2Bh
  (1401050) is poked to 9; counter 30h (1401230) = C7h gives the
  babality / friendship turn; random_seed (105B950/960) poked at 5993 picks
  the branch: fatal_a, fatal_b, animality, friendship, babality all seen.
- moves/throw_praise: kode_flags = 2 (kode 010010) poked after round_setup, a
  throw -> "WELL DONE THROW !".
- moves/vs_battle_42 / _999 / _100: match_count poked before the 2 player VS
  screen: vs_battle_number (was vs_match_count) "BATTLE n"; 100 -> the hidden
  realm via match_100_check.
- moves/sindel_fly: Sindel's levitation steered.
- moves/cyrax_bombs: hold LK 60 frames (the low kick must end; release_check
  wants LK pressed 10h+ frames before), then F F +HK (far bomb) / B B +HK
  (close bomb) with LK held. Names fixed: cyrax_hk_vs_607 -> cyrax_ff_hk (the
  607h test skips an already-bombed opponent), old cyrax_ff_hk ->
  cyrax_bb_hk, do_* likewise, cyrax_fall_loop -> cyrax_bomb_bounce,
  react_cyrax_fall_kick -> react_cyrax_bomb (attack 15h, the blast).
- human_smoke.txt and subzero_iceball.txt moved to tools/inputs/moves (with
  .pokes) so make pcs runs them (they were not run by any target).
- bot.rs: game_state 0Bh is also Kahn's defeat; the bot coined up and pressed
  START there, cutting kahn_crumble short (the bot_tower runs never reached
  past its third step). It now waits 1800 frames in 0Bh first; bot_tower2
  then plays the crumble through to the treasures (78993).
- Test menu: test_menu_8 (EXIT TEST MENU), test_menu_2_pages (audit pages),
  test_util_0..6 (each UTILITIES item with YES: clear credits ... full factory
  restore), test_adjust_N now also move the stick (adj_value_up / _down),
  diag_sub_4_1..4 (green, blue, colour bars, crosshatch), diag_sub_3_1 (play
  sounds). All in make pcs.
- tools/inputs/system_report.txt (+ .pokes): CMOS adjustment 22h = EDB0h
  (what crash_vector_report logs) with the adjustment checksum fixed
  (1408B00 = NOT(sum of the B0h adjustment bytes from 1408000), here FDC5h)
  -> attract_crash_check -> system_report "SYSTEM REPORT: OFFSET - 0 HEX ..."
  (fmt_hex's first run). The other formatter branches (%b, %s, %u, \a-\i
  control args) are library code no string uses.
- unref_ejb_endings_menu FFB85750 `code`: a "CHARACTER ENDINGS" menu nothing
  points to; its items are the ejb_cast_<char> handlers.
- unref_ prefixes: unref_move3_08_proj(_proc), unref_move2_0B_air (Sindel's
  levitation begun in the air), unref_realm_spawner_proc.
- tools/random_play.py + `make random` (new, ~7 min): random-input 1 player
  games (P1 health poked full every 20 frames, rounds end by time-out), every
  fighter seed 1, two seed 2, six against a CPU Motaro / Kahn (--boss); merged
  into build/pcs/random.*. 24 games gave +369 executed instructions, the
  boss ones +37; a two-player random variant gave only +10 (not kept).
  New labels from them named: jax_grab_victim, cpu_crouch_block_upper,
  text_draw_30002, adj_value_print_bcd.
- tools/inputs/challenger.txt (+ .pokes): P2 coins and presses START during
  a 1 player fight -> start_press_fight, mode select "PLAYER 1 PLAYS FREE",
  the fighter select, a 2 player fight. tools/inputs/volume_buttons.txt: the
  cabinet volume buttons in attract -> VOLUME ADJUST. Both in make pcs.
- Checked after the --poke / bot changes: make recomp, 60M recompiled =
  interpreted (PC FF805C80, cycles 171054732, blits 84407), abcheck 130M
  two_player_normals identical (97.8%).
- cpu_skill (1062270, 0-9; each match sets it): a higher skill makes
  cpu_answer_pick's random roll pass more often. moves/cpu_sindel_ans
  (cpu_sindel with skill 9 and random_seed pokes) runs
  cpu_vs_sindel_air_dflk_ans. random_play.py --skill N pokes it every 300
  frames; `make random` now also runs 6 games with --skill 9 (+35).
- tools/dead_refs.py PCS...: never-run functions whose every caller is inside
  an unref_ function (to a fixpoint). 35 renamed unref_: the tower screen
  helpers (unref_tower_screen_b, _wait_button, _scroll_up ...), the
  unref_ejb_endings_menu items (unref_ejb_cast_<char>), the unref_sabotage
  cases, unref_realm_burst_*, unref_move_to_opp_*, unref_obj_at_a10_plus,
  unref_flags_set_1_list. It prints nothing now.
- Bosses: p1_char is 1060A30 (p2_char 10615E0 - BB0h, like the health
  words). moves/kahn_vs_motaro: P1 poked to Motaro, the CPU to Kahn, P1 idle
  with health held -> Kahn's charge (override 6) -> motaro_react_knock.
  moves/jade_kahn: Jade's shadow kick (override 3) on a poked Kahn ->
  kahn_react_shadow_kick. moves/kahn_collapse: finishers 05_02 with P2 poked
  to Kahn -> fighter_collapse -> kahn_collapse. Sonya's D F +LP (override
  6) is a projectile Motaro deflects. Kahn vs Kahn, Motaro vs Motaro and P1
  Kahn vs CPU Motaro add nothing.
- graveyard_obj_a / graveyard_scale_obj / scale_center_pos: named from an
  object script at ~FF958100 that nothing found points to; never run.
- Emulator: `--dsw HEX` sets the DIP switch word (port 187FFA0, active low,
  default wolfunit::DSW_DEFAULT FD7Dh). `--watch` now takes CMOS words too
  (1400000-145FFFF). `--at` lines also print a3, a11, a14 (appended).
- DIP bits flipped one at a time on coin_start (executed gains): bit 0 +117
  (test switch: boots into the test menu), 7 +49 (diag_dip_coinage: coinage
  from the DIPs), 1 +14 (coin_right), 12 +7 (attract_mute), 10 +5
  (select_mode_screen), 9 +3 (powerup_test_dip FFBA2110: raw bit 9 set ->
  diag_test_start's power-up tests), the rest 0. make pcs runs dsw_test
  (FD7C), dsw_coin (E9FF = bits 1, 7, 10, 12 together, same gain as apart)
  and dsw_powerup (FF7D). Reached is unchanged (static flow already had
  them); executed 49327 -> 49521.
- tools/cmos_adj.py CMOS FRAME N=V...: --poke list setting CMOS adjustments
  with the checksum fixed. The file stores CMOS words little-endian (byte =
  word's low half), so adjustment N's long is at file byte 2*(800h + 4N);
  build/mame/cmos.bin holds the defaults with a valid checksum (FF62h).
- Endurance pairs: the bot's rounds all end on time (round end A11 = 3), and
  endurance_pair_next only lets the partner in when A11 (0 = P1 won by KO in
  health_outcome) is the human's side. make pcs's bot_endurance (--tower 2
  with tools/inputs/bot_endurance.pokes: P1 health held from 55000, P2's
  health 0 at 56500) -> endurance_char_next, endurance_partner_in (Sonya
  walks in after Kano), +39.
- moves/mileena_air_sais: HP held, jump, released in the air -> the sais'
  air branch (+36).
- make cpuvs now also reruns every special against a cpu_skill 9 CPU
  (build/cpuvs/skill9 -> build/pcs/cpuvs_skill9.*): +115 executed, new label
  cpu_jump_up_wait (cpu_vs_sheeva_bdbhk_ans). make cpuvs takes ~20 min now.
- Checks after the --dsw / --watch / --at changes: make recomp, 60M
  recompiled = interpreted (FF805C80, 171054732, 84407), abcheck 130M
  identical (97.8%).
- tools/kombos.py + `make kombos` -> build/umk3_l12.kombos.txt: every
  fighter's kombo strings, from close_hp's (FF9F2BA0) and close_kick's
  (FF9F2EA0) step trees (record layout in the tool's docstring; the stick
  conditions come from the FF9F8230 table: 1 back, 3 toward, 4 down, 6 up
  ...). Only Sheeva's HP HP LP F+HP uses combo_descs 9 (hit reaction 17h,
  react_kombo_19): moves/sheeva_kombo runs it (+27). Timing: a press counts
  2 frames after the input line (button words at 1062590 + 10h per button),
  and must land in the step window's last frames.
- moves/cyrax_air_throw: Cyrax's air throw is LP during his cyrax_bl_air
  leap (D F +BL at an airborne opponent), within 30h / 50h: cyrax_lp ->
  air_throw -> cyrax_air_throw (+30).
- tools/inputs/two_on_two_timeout.txt (+ .pokes): a 2 on 2 where nobody moves
  after the team select, P2's health poked lower: the time-out at 10944 ->
  team_fighter_down case 3, team_round_timeout (+13). With equal healths it
  is a draw and team_fighter_down is not called.
- random_play.py --boss takes any fighter id (hex): make random now also
  plays Liu Kang against a skill 9 CPU of each fighter 00-17h.

## Session 80 (2026-12-06): running unreferenced code (tools/proc_jump.py)
- tools/proc_jump.py [--call|--ja] PROC ADDR FRAME [A8=..]: a --poke list
  that wakes a sleeping process at ADDR (sleep +30h = 1, saved A7 +E0h; saved
  A8-A11 at +C0h/+A0h/+80h/+60h). PROC is an address or [VAR] (p1_proc
  [1060A10], p2_proc [10615C0]). --call (RETS subroutines) and --ja (GETPC/JA
  code left by MMFM A12,A7 / EXGPC: moves, screens) write a stub into the
  process block at +400h (CALLA ADDR or MOVI ret,A7 / MOVE A7,-*A12,1 / JA
  ADDR; then MOVK 1,A0 / CALLA process_sleep / JA back) and run it from RAM,
  so the code runs once and the process idles. Without a stub a move entered
  directly returns through whatever is on A12 (crash_vector_report, a reset).
  The pokes land at frame boundaries, when every process is asleep. --procs F
  lists the processes (game flow = id 5, 106AEF0 in coin_start fights).
- smoke_animality (animality table entry 0Eh; Smoke has no animality input):
  moves/smoke_animality = Kano's animality (finishers 00_04) with his char
  (obj +1F0h, [10609D0]+1F0) poked to 0Eh at 4300, before move_animality's
  char_jump at 4312: a red-outlined bull charges and gores the opponent, then
  "SMOKE WINS" and robot Smoke. animality_none / friendship_none (fighters
  14h-17h) the same way (char 14h). Every char_jump table entry has now run
  (build/tmp/s80/cj.py lists unexecuted ones).
- unref_busorez_scene (moves/unref_busorez_scene, game-flow process at 3000):
  stage 10h is the portal (vortex) background; the scene pans it right and
  left forever.
- unref_ejb_endings_menu (EJB menu process 10732C0 at 2690): the "CHARACTER
  ENDINGS" menu lists every fighter; an item pushes A0 (its id) and pops it
  unused, so every item plays the same cast_of_characters / design_team /
  credits_pages, then warm_start.
- unref_fight_list (A11 = FFB57B40, ROM words 3 4 1 2 FFFF): Nightwolf vs
  Sub-Zero, then Sonya vs Jax, one round each (kode_battle_on), then the
  return goes into the old caller and the game resets to attract.
- unref_belltower_fly_up (was unref_opp_fly_up; --call in P1's process):
  shares bg_stream FF956FE0 and the debris images with bell_tower_fatality_cb
  (an older Bell Tower stage fatality start?); the fighter flies straight up
  out of view, the shadow stays.
- unref_move3_08_proj (--ja in Sub-Zero's process 10739B0): the kneeling
  iceball anim and a projectile that freezes, like the iceball; _close (P1 x
  270h, P2 2A0h): it hits at once (loc_FFAAE980).
- unref_move2_0B_air (--ja while Sindel is in a jump): she levitates from the
  jump.
- unref_realm_spawner (realm_stars' process in the ejb_menu_6 shooter): small
  figures (image FFD69010, yellow hair / blue top) drift down the paths.
- unref_price_text (--call): "1 CREDIT / 1 COIN" low on the screen.
  unref_diag_coinage: the same in the diagnostics font, drawn into the bitmap.
  unref_coin_meter_tick: coin meter 1 pulses (coin_meter_proc).
- unref_sabotage and its cases (game-flow process at 3000): both_dead = DRAW,
  p2_dead = P1 wins the round, sleep = the fight never ends, same_char = the
  next round Reptile vs Reptile; the entry's random pick here is p1_dead.
- Dead ends: unref_tower_screen_body (in a tower climb) loads stage 13h with a
  wrong palette and pal_queue_flush then loops for ever (stale data).
  graveyard_obj_a in the credits graveyard: nothing new visible.
  crumble_kahn_anim never runs in the real game: FF98FF10 sets it as Kahn's
  process entry, but gradient_fade_in kills that process the same frame and
  reuses the block for an id 101h fade piece.
- CPU bosses: p2_char poked at 2381 only takes when the base's fight starts
  after 2381 (Liu Kang bases: set at 2380). For others (Sheeva 0B_03: 2342,
  Kitana 0F_00: 2260) p2_char is set from the tower list and read in the same
  frame. Robust: point the tower list (10622B0 long, set at 1815-1896) at a
  ROM list word at 2100: FFA87A00 = 18h 19h (Motaro, then Kahn), FFA87A10 =
  19h. make cpuvs's boss runs and random_play.py --boss (boss_pokes: any
  fighter in the tower lists FFA879A0-FFA88960; 16h / 17h fall back to the
  p2_char poke) now do this. moves/motaro_cpu_sheeva_du (Sheeva D U ->
  motaro_vs_sheeva_du / _end) and moves/motaro_cpu_jumps (motaro_vs_jump_attack,
  _jump_in, _60C).
- Stage viewer: tools/proc_jump.py --ja --pre FF9B6460 106AEF0 FF9BEB40 3000
  A11=N with coin_start (to 2990): screen_reset_hud, then unref_busorez_scene
  past its MOVK 10h,A11 pans stage N. 0Fh / 11h = the stone "ULTIMATE" select
  backdrop, 13h = the portal path with posts (only unref_tower_screen_b loads
  it; it draws fine here, so the tower screen hang is its own data), 14h = a
  grey spotlight no code loads, 15h = mode select's marble panels, 17h = the
  red portal path (bio_backdrop), 18h = Noob's dark hall. Static stage loads:
  build/tmp/s80 notes in symbols.txt (session 75 stage list).
- proc_jump.py stubs MOVI any of A0-A11 (after the --pre calls).
- Renamed from reading: unref_pal_cycle_list (was unref_pal_load_fatal: a
  pal_cycle_proc variant cycling a colour list), unref_pal_slot_free (was
  unref_proc_id_check: palette_slots[A0] +20h = 0, +30h = frame_count).
- make random rerun with the boss fix: executed 50139 -> 50253 (the boss18
  games now meet Motaro: motaro_think in rand_05/09/0A_00_3_boss18).
- Portal orphans: FF958110 unref_portal_spark_start / FF958330
  unref_portal_spark and FF9581A0 unref_portal_block_start / FF95BC40
  unref_portal_block_zoom (were graveyard_obj_a / graveyard_scale_obj: they
  are portal-stage effects nothing starts; moves/unref_portal_block).
- Orphan scan: build/tmp/s80/orphan2.py lists flow DW stretches that
  disassemble as code with 2+ CALLA / JA to known functions after a
  RETS / EXGPC / JA / JR, with no long in the ROM pointing at them (GETPC /
  JA calls are followed). 31 hits; all are now `code` entries at the end of
  symbols.txt ("Session 80: orphan code"). Notable:
  - FF8111A0 unref_entered_tournament: game_state 0Eh, "PLAYER 1 / 2 HAS
    ENTERED THE TOURNAMENT !" in a red box over the fight
    (moves/unref_entered_tournament).
  - FFB78020 unref_octopus_bookkeeping: a test-menu page "OCTOPUS
    BOOKKEEPING" (hours on, hours played 1 / 2 players, total plays,
    continues; Octopus = Hong Kong payment card)
    (moves/unref_octopus_bookkeeping, from test_menu_2_pages to 690).
  - FFA00D70 unref_fatality_stub before jade_fatality_b: in Jade's process
    at finish him her alt anim 0Ch never ends (light-blue backdrop stays).
  - unref_partner_drop_in, unref_streaks_screen, unref_select_side_portrait,
    unref_credit_status, unref_coin_meter2_tick: read only, not run.
- moves/unref_fight_list redone with --ja: entered by a plain wake-up it
  EXGPC'd to 0 at the list end and ran into the vector table (FFFFFE80),
  which gave flow 2 "undecodable word" problems. Now it idles; problems 0.
- make cpuvs rerun with the boss fix. Coverage now 50449 of 53758 (the total
  grew with the orphan code entries).
- moves/unref_streaks_screen: runs to its EXGPC, red-arch streaks backdrop.
- Not done: run the remaining orphans (
  unref_partner_drop_in in 2 on 2); unref_tower_screen_body still hangs.

## Session 81 (2026-12-06): pricing text, continue, old winner display, block names
- select_mode_price (select screen after a coin in attract): adjustment 11h
  (maximum credits) set and credits >= it: "MAXIMUM CREDITS !"
  (moves/select_max_credits, adj 11h = 1). Else, with CMOS word 1408AE0 =
  EABCh, the operator's custom message: 3 lines of 12h chars at adjustment
  bytes 78h / 8Ah / 9Ch (1408780 / 14088A0 / 14089C0, read by custom_msg_read,
  counted by custom_msg_count, drawn by custom_msg_line). No code writes
  EABCh (custom_msg_off clears it in audits_clear_all): the editor was left
  out. moves/select_custom_msg pokes three lines (they overlap the coinage
  text). Renamed from cmos_adj_read / adj_free_play_count / adj_screen_text /
  adj_1408ae0_clear.
- Custom coinage (moves/coinage_units: adjustments 6 = units a credit,
  7 = units for a bonus credit, 8 = minimum units): one coin shows
  "KREDITS:  1/2" (credits_text's fraction, adjustment 0Ah).
- tools/inputs/continue.txt (make pcs): coin_start loses; two coins and START
  on the credits screen (game_state 3, start_continue_normal /
  credits_short_continue) go back to mode select, where P1 must START again
  (JOIN IN) before HP picks; then UP + START on the starting square = random
  select in a 1-player game (random_select_normal; Sonya).
- tools/inputs/picker_locked.txt (make pcs): the picker hopping over the 3
  locked hidden squares (right across, up over).
- unref_level_arrive (was unref_partner_drop_in; moves/unref_level_arrive):
  an older start of level_attacker_drop: the fighter goes next to the
  opponent, name call, then leaps up from the bottom of the screen and lands.
- unref_winner_medal (was unref_select_side_portrait;
  moves/unref_winner_medal): a spinning dragon medallion by the round
  winner's bar and "n WINS" ("CHAMPION" below 2).
- Block reactions were named on the assumption index = hit reaction; the
  attack lists' blk column (build/umk3_l12.attacks.txt) gives the real use:
  0 block_special, 1/8 block_jump_attack (also roundhouse), 2 block_uppercut
  (moves/block_uppercut, was never run), 3 block_sweep, 6 block_kick, 7
  block_close_hp (and F+LK), 0Ah block_crouch_low, 0Bh block_crouch_hk, 0Fh /
  12h block_kombo_b / _a, 11h block_high_punch, 15h block_boss, 17h
  block_low_punch; 10h is in no attack list. Hit reactions were checked and
  match the hit column.
- crouch_time_inc (was proc_220_inc): proc +220h counts crouching frames,
  nothing reads it. cpu_vs_10D / 10E -> cpu_vs_sweep / cpu_vs_uppercut.
- Looked at, left: diag_test_start's unexecuted code is RAM-test failure
  paths; picker_fighter_proc's same-char palette check reads obj +1C0h = 2,
  never true for the select-screen figures; round_end 4 is never stored;
  hud_bars_blink_wait's process is created each round but never runs;
  sound_slot_play's sound lists are never started.
- Treasure 4's random-prize demos: fatality_demo_4-6, animality_demo_1-3
  and babality_demo (never picked: random(0Bh) - 1 stops one entry short)
  run when the game flow process (106DF80) is woken at each on the
  treasures screen (frame 14450 of tr_04's input, proc_jump --ja). make
  treasures now runs them as tr_12-18 (1.5G steps each). The babality demo
  works: "BABALITY DEMONSTRATION ONE", Kano and Sonya as babies.
- moves/kano_kombo: HP HP D+LP close up -> combo_descs 6 -> hit reaction
  16h, react_kombo_18 (never run before). moves/liukang_bike: the bicycle
  kick lands; react_liukang_lk_hold (hit reaction 56h) can never run: the
  air routine replaces the victim's entry with liukang_lk_hold_hit.
- tools/table_runs.py TABLE COUNT: a ROM pointer table's entries, run or
  NOT RUN by the traces; --switches: every executed switch_inline's cases
  no run reached. Left after this session: start_press_10 (game_state 10h,
  never stored, like 0Fh), start_continue_2on2 / mode_select_2on2 /
  mode_confirm_2on2 (play_mode 1 at a continue: P2 continuing after
  two_on_two.txt's 2 on 2 took case 0, play_mode already cleared).
- tools/inputs/two_on_two_double_ko.txt (+ .pokes, make pcs): both healths
  0 in a 2 on 2 -> team_round_draw -> game over at once, no partners.
  tools/inputs/tournament_ko.txt (+ .pokes, make pcs): the left fighter KOd
  in match 1 (tournament_second_wins), a double KO in match 2
  (tournament_round_draw: game over for the whole tournament).
- tools/inputs/coin_bill.txt (make pcs): the bill validator (slot 5, 4
  units) and a coin held too long (coin_debounce: bad, state 4).
- moves/realm_win: the realm shooter won (realm_enemies_left poked to 1):
  realm_win, then a reset to the boot screen.
- unref_credits_line_proc / unref_credits_line (were credits_screen_proc /
  _text): a "KREDITS: n" line low on the screen that redraws on a credit
  change; its only "ref" (FFD4E300) is image data. credits_text_pick is
  only called for a side in state 2, so credits_text_join ("PRESS START TO
  JOIN IN") and credits_text_insert ("INSERT KOIN TO JOIN IN"; were _start /
  _free) never run. babality_demo_victim (was design_team_stance).
- Renamed start_side_2 / start_side_3 and cases: start_continue (_normal,
  _2on2), start_random_select, random_select_normal / _2on2. Player state
  documented: 0 out, 1 playing, 2 lost (may continue), 3 joined / picking,
  4 picked.
- Careful: merge_traces deletes the per-run .pcs files; to add a run to a
  merged set (treasures, specials ...) rerun its make target, do not
  re-merge by hand (session 81 lost and rebuilt build/pcs/treasures.pcs).
- Checked: make recomp, 60M recompiled = interpreted (FF805C80, 171054732,
  84407), abcheck 130M two_player_normals identical (97.8%). flow problems 0.
- moves/jax_gotcha_wall: jax_gotcha_wall (was jax_slam_wall): the gotcha
  grab with the opponent within 40h of a wall: Jax steps back 8 frames
  first (P2 walks into the right corner while Jax walks up).
- tools/move_script.py block NAME BASE [WALK]: the base with P2 holding BL
  from 2590 (and P1 walking in WALK frames first); `make specials_blocked`
  runs every make specials script that way with WALK 70
  (build/pcs/specials_blocked.*) for the specials' blocked branches.
  Without the walk-in most moves miss from the round-start distance (only
  +4 instructions; with it +14: the CPU-vs runs had blocked most moves).
- The "Toasty" face: misc 34h toasty_popup (was level_fall_debris; image
  FFCE4DD0 slides in at the bottom right, sound A11). Three ways in:
  reaction_fx_proc's 4% roll after a kombo / uppercut reaction (sound 1Bh);
  misc 17h toasty_popup_wait (was level_fall_debris_2) from
  react_subzero_df_hp when the frozen victim's health is <= 8 (sound 1Ch;
  moves/subzero_frost_toasty); and a check at the end of
  stage_fatality_lair (Scorpion's Lair): both RUNs held 20h frames after
  the victim lands -> sound 66h, then both HPs -> the face with sound 1Dh
  (moves/lair_toasty). Nothing else tests both HPs (ANDI 1010h); the only
  other 440000h test (either RUN held) speeds up the kode entry timer.
- game_over (FF8137E0, was a loc_ inside human_side): game_state 0Bh; with
  all three hidden fighters unlocked it shows "GAME OVER" over the portal
  for 140h frames instead of game_over_kode (whose own unlock checks repeat
  game_over's): tools/inputs/game_over_unlocked.txt (+ .pokes, make pcs).
- The last three mechanical names: unref_ejb_box, text_draw_30001_dup,
  unref_sabotage_sleep. flow.funcs: 3253 functions, all named.
- Checked again after the new labels: make recomp, 60M recompiled =
  interpreted (FF805C80, 171054732, 84407), abcheck 130M identical (97.8%),
  flow problems 0.

## Session 82 (2026-12-06): every kombo string played (tools/kombo_runs.py)
- tools/kombo_runs.py / `make kombo_runs` (build/kombo, merged into
  build/pcs/kombo_runs.{pcs,jumps}; ~40 minutes on 8 cores): plays each string
  tools/kombos.py lists for every make specials fighter (00-15h; 16h / 17h
  share Scorpion's / Kano's roots) against an idle P2: walk in 2600-2660,
  the opener (close HP, or LK for close_kick) at 2662, then one press per
  step. build/kombo/report.txt: hits / expected, damage per hit (P2 health
  1061610), hit and press frames. Result: 87 of 89 strings land every
  hit (2-7 hits, 22-70 damage; Sheeva's 7-hit HP string is the most); the
  other two are Mileena's (below). Coverage +13 (51016 of 53761).
- How the kombo loop (FF9F7340) takes a step, found while writing it: the
  step's animation plays, then close_hp_buttons runs once a frame for the
  window (record +00h low byte, 9 in every record) at FF9F7610 (`--at
  FF9F7610` shows the window). One press anywhere from the previous step's
  start (kombo_press_clear) to the window's end is taken. Input gotcha: a
  button released for only one frame is not seen as released (watch
  hp_press_frame 1062450: press 1 / release 1 sets it once, press 1 /
  release 2 every time), so one-frame mashing is a hold and only its first
  press (before the step started) counts. A step with a stick condition needs the stick held before the
  press frame (2 frames; changing it on the press frame fails). The tool
  reads each window from the run that ends one step earlier and presses at
  its first frame.
- kombo_cond_df (was air_input_check, FF9F84B0): kombo condition 2 is a
  stick sequence check, match_input_seq FF9E6B00 = Nightwolf D F +HP's
  sequence (down, then toward). Nightwolf's HP HP LP D F +HP ender
  (close_hp_special) and Mileena's ... HK HK D F +LK both work with D, D+F,
  F before the press. match_input_seq: stick sequences have a mirrored copy
  60h on, taken when the process at *A13(290h) has its opponent to the left
  (kombo_cond_df stores A13 there first).
- Mileena's two strings stop at the step after D F +LK: its condition 7 is
  close_hp_cond_never (CLRC). Condition 8 (close_hp_half_dmg) is in no
  string. tools/kombos.py prints condition 5 as "h3:" (half damage from the
  victim's third hit) and 8 as "h:".
- Damage per hit matches build/umk3_l12.attacks.txt's kombo table (dmg
  column; close HP 16, close kick 18, kombo hits 3 / 7 / 10) except: from an
  "h3:" step on (close_hp_half_dmg_3, with 3+ hits) every hit is halved
  (Kabal's 3s become 1s, his B+HK 10 -> 5); desc 4 enders (Jax's B+HP,
  Sub-Zero's B+HK) come out halved without it (7 -> 3); Nightwolf's D F +HP
  ender does 9.
- tools/random_play.py --level N (pokes cpu_level 1062FB0 every 300 frames
  from 2100). 32 runs (Motaro / Kahn at levels 0-3, skill 9 CPUs at levels
  2/3; build/tmp/r82.sh, not in the Makefile) added only 4 instructions:
  random play is saturated.
- Looked at, left: react_subzero_df_hp's Kabal branch (FFAEDAF0: a frozen
  Kabal in one of four frames FF8D4940-4A00 gets char_anim_alt 1; they are
  frames of Kabal's char anim 4Ah (script FF8D4540, his table FF8C5BE0); no
  code loads 4Ah with a MOVI, and it is not his crouch or block).
- kombo_press_clear (was close_hp_cpu_state, FF9F80C0): clears this side's
  second press-frame copies (1062590, 20h per button, P2 +10h; the
  button_frame_ptrs +20h words) at each kombo step start. close_hp_buttons
  takes a record when its button's copy is nonzero and at most one other
  button (besides the last step's) was pressed since, then its condition.
- crouch_attack_end: recovers 8 frames after a miss, 10h after a hit
  (do_attack's C), then crouch frames (+220h) + 26h.
- kombo_loop (FF9F7340, was loc_): a CPU fighter there sleeps 4 frames per
  step, then with cpu_skill >= 2 takes the node's first record (so the CPU
  only ever does each fighter's first-listed string), below 2 it stops.
- Checked after the new labels: make recomp, 60M recompiled = interpreted
  (FF805C80, 171054732, 84407), abcheck 130M identical (97.8%), flow
  problems 0, 3253 functions all named.
- As P2 (facing left; build/tmp only: base 00_00 with p2_char 10615E0=3@2381,
  P2 walking in on 2L): Nightwolf's HP HP LP D F +HP lands all 4 with D then
  toward (screen left) and stops at 3 with D then screen right: the
  mirrored sequence works. P2's LP / LK / RN are IN1 bits 4 / 5 / 6
  (move_script.py codes now takes 2LP 2LK 2RN).
