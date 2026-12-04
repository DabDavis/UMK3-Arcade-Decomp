#!/usr/bin/env bash
# Check our sound board's timing against MAME's: every access to the latches
# between the main CPU and the DCS (main CPU writes and reads of the sound
# port, the sound CPU's reads and writes of its side), with the time of each.
#
#   tools/dcs_check.sh [SECONDS]
#   UMK3_FLAGS=--recomp tools/dcs_check.sh    (extra flags for our run)
#
# Runs MAME (headless, no inputs) for SECONDS of emulated time (default 60),
# logging the accesses from Lua taps, then our emulator (UMK3_LATCHLOG) for
# long enough, and diffs the two logs over MAME's span. Both use the CMOS
# from tools/cpu_compare.sh, the security PIC and the sound ROMs.
# Output in WORK (default build/dcs): mame_latch.txt, ours_latch.txt.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ROMPATH="${ROMPATH:-/opt/fightcade/emulator/fbneo/ROMs}"
WORK="${WORK:-$ROOT/build/dcs}"
SECS="${1:-60}"
mkdir -p "$WORK"/{cfg,nvram/umk3}
cmos="$ROOT/build/mame/cmos.bin"
[ -f "$cmos" ] || { echo "no $cmos: run tools/cpu_compare.sh once to make it" >&2; exit 1; }
cp "$cmos" "$WORK/nvram/umk3/nvram"
lua="$WORK/latch.lua"
cat > "$lua" <<LUA
local f = io.open("$WORK/latch.log", "w")
local dcs = manager.machine.devices[":dcs:dcs"]
local main = manager.machine.devices[":maincpu"]
local function log(what, data)
  f:write(string.format("%s %04X %s\n", what, data, tostring(manager.machine.time)))
end
-- keep the tap handles referenced, or they are collected and removed
latch_taps = {
  dcs.spaces["data"]:install_read_tap(0x3400, 0x3403, "lr", function(off, data, mask) log("ADSP R", data) end),
  dcs.spaces["data"]:install_write_tap(0x3400, 0x3403, "lw", function(off, data, mask) log("ADSP W", data) end),
  dcs.spaces["program"]:install_read_tap(0x3000, 0x3003, "pr", function(off, data, mask) log("ADSP R", data >> 8) end),
  dcs.spaces["program"]:install_write_tap(0x3000, 0x3003, "pw", function(off, data, mask) log("ADSP W", data >> 8) end),
  main.spaces["program"]:install_write_tap(0x01680000, 0x0168001f, "mw", function(off, data, mask) log("MAIN W", data) end),
  main.spaces["program"]:install_read_tap(0x01680000, 0x0168001f, "mr", function(off, data, mask) log("MAIN R", data) end),
}
LUA
mame umk3 -rompath "$ROMPATH" -cfg_directory "$WORK/cfg" -nvram_directory "$WORK/nvram" -nonvram_save \
    -keyboardprovider none -mouseprovider none -joystickprovider none -lightgunprovider none \
    -skip_gameinfo -autoboot_script "$lua" -autoboot_delay 0 \
    -video none -sound none -nothrottle -seconds_to_run "$SECS" >/dev/null 2>&1
mv "$WORK/latch.log" "$WORK/mame_latch.txt"
# Our run: 6.25 MHz main CPU, at least one instruction a cycle; a bit more
# time than MAME's is plenty.
cargo build --release -q -p umk3
steps=$(( (SECS + 1) * 6250000 ))
UMK3_LATCHLOG="$WORK/ours_latch.txt" "$ROOT/target/release/umk3" run "$ROOT/build/umk3_l12_prog.bin" "$steps" \
    --cmos "$cmos" --snd "$ROOT/build/umk3_snd.bin" --pic "$ROOT/build/umk3_pic.bin" ${UMK3_FLAGS:-} >/dev/null
n=$(wc -l < "$WORK/mame_latch.txt")
head -n "$n" "$WORK/ours_latch.txt" > "$WORK/ours_latch_n.txt"
if cmp -s "$WORK/mame_latch.txt" "$WORK/ours_latch_n.txt"; then
    echo "$n latch accesses in ${SECS}s match MAME's (values and times)"
else
    echo "latch accesses differ from MAME's (< MAME, > ours):"
    diff "$WORK/mame_latch.txt" "$WORK/ours_latch_n.txt" | head -20 || true
    exit 1
fi
