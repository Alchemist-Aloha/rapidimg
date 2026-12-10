#!/usr/bin/env bash
# Run every scenario in steps/ against two binaries and put the screenshots side by side.
# usage: tools/guitest/compare.sh A_BINARY B_BINARY OUTDIR  -> OUTDIR/{a,b}/<scenario>/,
# OUTDIR/cmp/<scenario>-<step>.png (A left, B right) and OUTDIR/rmse.txt (largest first).
set -euo pipefail
T=$(cd "$(dirname "$0")" && pwd)
A=$1; B=$2; OUT=$(mkdir -p "$3" && realpath "$3"); mkdir -p "$OUT/cmp"
for s in "$T"/steps/*.txt; do
  n=$(basename "$s" .txt)
  "$T/run.sh" "$A" "$OUT/a/$n" "$s"
  "$T/run.sh" "$B" "$OUT/b/$n" "$s"
  for f in "$OUT/a/$n"/*.png; do
    p=$(basename "$f"); [ -f "$OUT/b/$n/$p" ] || continue
    d=$(magick compare -metric RMSE "$f" "$OUT/b/$n/$p" null: 2>&1 | grep -oE '\(([0-9.e-]+)\)' | tr -d '()' || true)
    echo "$d $n/$p"
    magick "$f" "$OUT/b/$n/$p" +append -resize 50% "$OUT/cmp/$n-$p"
  done
done | sort -rn > "$OUT/rmse.txt"
cat "$OUT/rmse.txt"
