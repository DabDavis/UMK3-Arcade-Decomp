#!/usr/bin/env bash
# Run the Rust interpreter in lockstep with MAME and stop at the first difference.
#
#   tools/cpu_compare.sh [MAX_INSTRUCTIONS] [-- extra umk3 compare args]
#
# MAME (headless; host keyboard/joystick ignored, so no inputs) traces the main CPU with the full
# register state before every instruction into a FIFO; `umk3 compare` reads it.
# Both sides boot from the same valid CMOS image, build/mame/cmos.bin: MAME's
# factory settings, saved once from a MAME boot. (An empty CMOS stops the game
# on "ERRORS DETECTED -- ANY BUTTON TO CONTINUE".) Delete it to regenerate.
# Env: ROMPATH (default: Fightcade's FBNeo ROM folder), SECONDS (emulated time, default 60)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ROMPATH="${ROMPATH:-/opt/fightcade/emulator/fbneo/ROMs}"
WORK="$ROOT/build/mame"
MAX="${1:-100000000}"
mkdir -p "$WORK"/{cfg,nvram,tmp}
cmos="$WORK/cmos.bin"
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
fields=$(printf ' %%X%.0s' $(seq 33))
cat > "$lua" <<LUA
local dbg = manager.machine.debugger
dbg:command('trace $fifo,maincpu,noloop,{tracelog "R$fields|",pc,st,a0,a1,a2,a3,a4,a5,a6,a7,a8,a9,a10,a11,a12,a13,a14,sp,b0,b1,b2,b3,b4,b5,b6,b7,b8,b9,b10,b11,b12,b13,b14}')
dbg:command("go")
LUA
mame umk3 -rompath "$ROMPATH" -cfg_directory "$WORK/cfg" -nvram_directory "$WORK/nvram" -nonvram_save \
    -keyboardprovider none -mouseprovider none -joystickprovider none -lightgunprovider none \
    -skip_gameinfo -debug -debugger none -autoboot_script "$lua" -autoboot_delay 0 \
    -video none -sound none -nothrottle -seconds_to_run "${SECONDS_TO_RUN:-60}" >/dev/null 2>&1 &
mame_pid=$!
trap 'kill $mame_pid 2>/dev/null || true; rm -f "$fifo" "$lua"' EXIT
"$ROOT/target/release/umk3" compare "$ROOT/build/umk3_l12_prog.bin" "$fifo" --max "$MAX" --cmos "$cmos" --gfx "$ROOT/build/umk3_l12_gfx.bin"
