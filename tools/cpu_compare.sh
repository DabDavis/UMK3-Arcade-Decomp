#!/usr/bin/env bash
# Run the Rust interpreter in lockstep with MAME and stop at the first difference.
#
#   tools/cpu_compare.sh [MAX_INSTRUCTIONS] [-- extra umk3 compare args]
#
# MAME (headless; host keyboard/joystick ignored, so no inputs) traces the main CPU with the full
# register state and total cycle count before every instruction into a FIFO; `umk3 compare` reads it.
# Both sides boot from the same valid CMOS image, build/mame/cmos.bin: MAME's
# factory settings, saved once from a MAME boot. (An empty CMOS stops the game
# on "ERRORS DETECTED -- ANY BUTTON TO CONTINUE".) Delete it to regenerate.
# Env: ROMPATH (default: Fightcade's FBNeo ROM folder), SECONDS_TO_RUN (emulated time,
#      default 60), WORK (scratch folder, default build/mame; use another to run two at
#      once), SNAP=DIR [EVERY=N]: both sides save every Nth frame (default 60), MAME's
#      as DIR/mame/NNNN.png, ours as DIR/ours/fNNNNNN.ppm, for tools/frame_diff.sh;
#      with DUMP=K also palette, I/O registers and VRAM at frame K (DIR/*/dump.txt).
#      INPUTS=FILE: an input script (rust/umk3/src/input.rs) for both sides.
#      PIC=FILE: run the security PIC's program (tools/prep_pic.py) instead of
#      simulating its replies. SND=FILE: run the DCS sound board from its ROMs
#      (tools/prep_snd.py) instead of the stand-in.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ROMPATH="${ROMPATH:-/opt/fightcade/emulator/fbneo/ROMs}"
WORK="${WORK:-$ROOT/build/mame}"
MAX="${1:-100000000}"
mkdir -p "$WORK"/{cfg,nvram,tmp}
cmos="$ROOT/build/mame/cmos.bin"
if [ ! -f "$cmos" ]; then
    echo "making $cmos (one MAME boot)..." >&2
    rm -rf "$WORK/tmp/nv"
    mame umk3 -rompath "$ROMPATH" -cfg_directory "$WORK/cfg" -nvram_directory "$WORK/tmp/nv" \
        -skip_gameinfo -video none -sound none -nothrottle -seconds_to_run 12 >/dev/null 2>&1
    cp "$WORK/tmp/nv/umk3/nvram" "$cmos"
fi
rm -rf "$WORK/nvram/umk3"; mkdir -p "$WORK/nvram/umk3"
cp "$cmos" "$WORK/nvram/umk3/nvram"
fifo="$WORK/tmp/cpu.fifo" lua="$WORK/tmp/cpu.lua"
rm -f "$fifo"; mkfifo "$fifo"
fields=$(printf ' %%X%.0s' $(seq 34))
cat > "$lua" <<LUA
local dbg = manager.machine.debugger
dbg:command('trace $fifo,maincpu,noloop,{tracelog "R$fields|",pc,st,a0,a1,a2,a3,a4,a5,a6,a7,a8,a9,a10,a11,a12,a13,a14,sp,b0,b1,b2,b3,b4,b5,b6,b7,b8,b9,b10,b11,b12,b13,b14,totalcycles}')
dbg:command("go")
LUA
snap_args=() mame_snap=() input_args=() pic_args=()
if [ -n "${PIC:-}" ]; then pic_args=(--pic "$PIC"); fi
if [ -n "${SND:-}" ]; then pic_args+=(--snd "$SND"); fi
if [ -n "${INPUTS:-}" ]; then
    # Input script (rust/umk3/src/input.rs): set the IN0/IN1/IN2 fields from
    # each line once frame FRAME is done; frames counted as for snapshots.
    { echo "local inputs = {"
      sed 's/#.*//' "$INPUTS" | awk 'NF == 4 { printf "  {%d, 0x%s, 0x%s, 0x%s},\n", $1, $2, $3, $4 }'
      echo "}"; } >> "$lua"
    cat >> "$lua" <<'LUA'
local ports = manager.machine.ioport.ports
local function set(tag, word)
  for _, f in pairs(ports[tag].fields) do
    f:set_value(((word & f.mask) == 0) and 1 or 0)
  end
end
local iframe, inext = 0, 1
emu.register_frame_done(function()
  while inputs[inext] and inputs[inext][1] <= iframe do
    local l = inputs[inext]
    set(":IN0", l[2]); set(":IN1", l[3]); set(":IN2", l[4])
    inext = inext + 1
  end
  iframe = iframe + 1
end)
LUA
    input_args=(--inputs "$INPUTS")
fi
if [ -n "${SNAP:-}" ]; then
    every="${EVERY:-60}"
    rm -rf "$SNAP/mame" "$SNAP/ours"; mkdir -p "$SNAP/mame" "$SNAP/ours"
    cat >> "$lua" <<LUA
local frames = 0
emu.register_frame_done(function()
  if frames % $every == 0 then manager.machine.video:snapshot() end
  frames = frames + 1
end)
LUA
    mame_snap=(-snapshot_directory "$SNAP/mame" -snapname "%i")
    snap_args=(--snap "$SNAP/ours" --every "$every")
    if [ -n "${DUMP:-}" ]; then
        # Palette, TMS I/O registers, video control (not readable: FFFF) and VRAM
        # as the CPU sees it, at frame DUMP; same format as `umk3 --dump`.
        cat >> "$lua" <<LUA
local sp = manager.machine.devices[":maincpu"].spaces["program"]
local dframe = 0
emu.register_frame_done(function()
  dframe = dframe + 1
  if dframe - 1 == $DUMP then
    local f = io.open("$SNAP/mame/dump.txt", "w")
    for a = 0x01880000, 0x018ffff0, 16 do f:write(string.format("P %04X\\n", sp:read_u16(a))) end
    for a = 0xc0000000, 0xc00001f0, 16 do f:write(string.format("I %04X\\n", sp:read_u16(a))) end
    f:write("C FFFF\\n")
    for a = 0, 0x3ffff0, 16 do f:write(string.format("V %04X\\n", sp:read_u16(a))) end
    f:close()
  end
end)
LUA
        snap_args+=(--dump "$DUMP")
    fi
fi
mame umk3 -rompath "$ROMPATH" -cfg_directory "$WORK/cfg" -nvram_directory "$WORK/nvram" -nonvram_save \
    -keyboardprovider none -mouseprovider none -joystickprovider none -lightgunprovider none \
    -skip_gameinfo -debug -debugger none -autoboot_script "$lua" -autoboot_delay 0 \
    "${mame_snap[@]}" -video none -sound none -nothrottle -seconds_to_run "${SECONDS_TO_RUN:-60}" >/dev/null 2>&1 &
mame_pid=$!
trap 'kill $mame_pid 2>/dev/null || true; rm -f "$fifo" "$lua"' EXIT
"$ROOT/target/release/umk3" compare "$ROOT/build/umk3_l12_prog.bin" "$fifo" --max "$MAX" --cmos "$cmos" --gfx "$ROOT/build/umk3_l12_gfx.bin" "${snap_args[@]}" "${input_args[@]}" "${pic_args[@]}"
