#!/usr/bin/env bash
# Compare the frames a `SNAP=DIR EVERY=N tools/cpu_compare.sh` run saved:
# MAME's DIR/mame/K.png against ours DIR/ours/f(K*N).ppm, pixel by pixel.
#
#   tools/frame_diff.sh DIR [EVERY]
#
# Prints the number of differing pixels per frame, and writes DIR/diff/K.png
# (ours | MAME | differences in red) for each frame that differs.
# Needs ImageMagick.
set -euo pipefail
dir="$1" every="${2:-60}"
mkdir -p "$dir/diff"
same=0 differ=0
for m in "$dir"/mame/*.png; do
    k=$((10#$(basename "$m" .png)))
    o=$(printf '%s/ours/f%06d.ppm' "$dir" $((k * every)))
    [ -f "$o" ] || continue
    n=$(compare -metric AE "$o" "$m" null: 2>&1 || true)
    if [ "$n" = 0 ]; then
        same=$((same + 1))
    else
        differ=$((differ + 1))
        echo "frame $((k * every)): $n pixels differ"
        compare "$o" "$m" -compose src -highlight-color red "$dir/diff/$k.d.png" 2>/dev/null || true
        montage -geometry +2+2 -tile 3x "$o" "$m" "$dir/diff/$k.d.png" "$dir/diff/$k.png"
        rm -f "$dir/diff/$k.d.png"
    fi
done
echo "$same frames identical, $differ differ"
