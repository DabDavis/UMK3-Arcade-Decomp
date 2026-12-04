#!/usr/bin/env bash
# Check the PIC16C57 core (rust/pic16c5x) against MAME's, and optionally our
# whole security-PIC timing.
#
#   tools/pic_check.sh [SECONDS]
#
# Runs MAME (headless) for SECONDS of emulated time (default 4), tracing the
# security PIC's PC with the debugger and logging, from Lua, every port read
# the PIC makes (register, value, MAME's time). Then:
#  1. replays the trace through our core, feeding it MAME's port values, and
#     stops at the first instruction where the PCs differ;
#  2. if OURS=FILE is given (a UMK3_PICLOG from a lockstep run, e.g.
#     `PIC=build/umk3_pic.bin UMK3_PICLOG=FILE tools/cpu_compare.sh N`),
#     diffs our port reads, times included, against MAME's.
# Output in WORK (default build/pic): pic.trace, ports.log.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ROMPATH="${ROMPATH:-/opt/fightcade/emulator/fbneo/ROMs}"
WORK="${WORK:-$ROOT/build/pic}"
SECS="${1:-4}"
mkdir -p "$WORK"/{cfg,nvram/umk3}
cmos="$ROOT/build/mame/cmos.bin"
[ -f "$cmos" ] || { echo "no $cmos: run tools/cpu_compare.sh once to make it" >&2; exit 1; }
cp "$cmos" "$WORK/nvram/umk3/nvram"
lua="$WORK/pic.lua"
cat > "$lua" <<LUA
local f = io.open("$WORK/ports.log", "w")
local pic = manager.machine.devices[":serial_security:pic"]
-- keep the tap handle referenced, or it is collected and removed
pic_taps = { pic.spaces["data"]:install_read_tap(0x00, 0x7f, "ports", function(off, data, mask)
  local r = off & 0x1f
  if r >= 5 and r <= 7 then
    f:write(string.format("R %X %X %s\n", off & 0x7f, data, tostring(manager.machine.time)))
  end
end) }
local dbg = manager.machine.debugger
dbg:command('trace $WORK/pic.trace,:serial_security:pic,noloop')
dbg:command("go")
LUA
mame umk3 -rompath "$ROMPATH" -cfg_directory "$WORK/cfg" -nvram_directory "$WORK/nvram" -nonvram_save \
    -keyboardprovider none -mouseprovider none -joystickprovider none -lightgunprovider none \
    -skip_gameinfo -debug -debugger none -autoboot_script "$lua" -autoboot_delay 0 \
    -video none -sound none -nothrottle -seconds_to_run "$SECS" >/dev/null 2>&1
cargo build --release -q -p pic16c5x --example replay
"$ROOT/target/release/examples/replay" "$ROOT/build/umk3_pic.bin" "$WORK/pic.trace" "$WORK/ports.log"
if [ -n "${OURS:-}" ]; then
    n=$(wc -l < "$OURS")
    grep '^R' "$WORK/ports.log" > "$WORK/mame_reads.log"
    head -n "$n" "$WORK/mame_reads.log" > "$WORK/mame_reads_n.log"
    if cmp -s "$WORK/mame_reads_n.log" "$OURS"; then
        echo "our $n port reads match MAME's (values and times)"
    else
        echo "our port reads differ from MAME's:"
        diff "$WORK/mame_reads_n.log" "$OURS" | head -20 || true
        exit 1
    fi
fi
