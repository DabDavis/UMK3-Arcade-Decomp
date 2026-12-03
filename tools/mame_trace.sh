#!/usr/bin/env bash
# Record gameplay in MAME, then replay it headless with the debugger tracing
# the main CPU, and collect the set of executed addresses.
#
#   tools/mame_trace.sh record NAME          play normally (window, sound); inputs saved
#   tools/mame_trace.sh trace NAME           replay NAME headless with tracing -> build/mame/pcs/NAME.pcs
#   tools/mame_trace.sh attract SECONDS      trace attract mode, no inputs -> build/mame/pcs/attract.pcs
#
# Every run starts from factory CMOS (NVRAM is never saved), so a replay sees
# exactly what the recording saw. Tracing runs at roughly 10% speed: a
# 5-minute recording takes about 50 minutes to trace.
# Env: ROMPATH (default: Fightcade's FBNeo ROM folder)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ROMPATH="${ROMPATH:-/opt/fightcade/emulator/fbneo/ROMs}"
WORK="$ROOT/build/mame"
PCSET="$ROOT/build/pcset"
mkdir -p "$WORK"/{inp,cfg,nvram,pcs,tmp}

common=(umk3 -rompath "$ROMPATH" -cfg_directory "$WORK/cfg" -nvram_directory "$WORK/nvram"
        -input_directory "$WORK/inp" -nonvram_save -skip_gameinfo
        -snapshot_directory "$WORK/tmp" -diff_directory "$WORK/tmp")

[[ -x "$PCSET" ]] || { echo "build/pcset missing: run 'make tracetools'" >&2; exit 1; }
# Factory CMOS for every run: clear anything a previous run left behind.
rm -rf "$WORK/nvram/umk3"

# Replay/run headless with the trace streamed through a FIFO into pcset.
run_traced() {
    local name="$1"; shift
    local fifo="$WORK/tmp/$name.fifo" lua="$WORK/tmp/$name.lua"
    rm -f "$fifo"; mkfifo "$fifo"
    cat > "$lua" <<EOF
local dbg = manager.machine.debugger
dbg:command("trace $fifo,maincpu,noloop")
dbg:command("go")
EOF
    "$PCSET" "$WORK/pcs/$name.pcs" < "$fifo" &
    local reader=$!
    mame "${common[@]}" -debug -debugger none -autoboot_script "$lua" -autoboot_delay 0 \
        -video none -sound none -nothrottle "$@" || true
    wait "$reader"
    rm -f "$fifo" "$lua"
}

case "${1:-}" in
    record)
        name="${2:?usage: record NAME}"
        echo "Recording to $WORK/inp/$name.inp. Play, then quit MAME (Esc) to finish."
        mame "${common[@]}" -window -record "$name.inp"
        ;;
    trace)
        name="${2:?usage: trace NAME}"
        [[ -f "$WORK/inp/$name.inp" ]] || { echo "no recording $WORK/inp/$name.inp" >&2; exit 1; }
        run_traced "$name" -playback "$name.inp" -exit_after_playback
        ;;
    attract)
        secs="${2:?usage: attract SECONDS}"
        run_traced attract -seconds_to_run "$secs"
        ;;
    *)
        sed -n '2,13p' "$0"; exit 1 ;;
esac
