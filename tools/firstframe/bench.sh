#!/usr/bin/env bash
# Launch-to-first-image benchmark of rapidimg frontends on a private headless umbriel.
# usage: tools/firstframe/bench.sh RUNS OUT.jsonl VIEWER=BINARY... 
#   e.g. bench.sh 20 out.jsonl gpui=target/release/rapidimg egui=target/release/rapidimg-egui
# Images: one directory per image under $IMG (default bench/work/img, see bench/run.sh), so no
# viewer lists or prefetches neighbours. Trials are interleaved and the viewer order is shuffled
# per trial; WARMUP launches per viewer and image are discarded.
set -euo pipefail
T=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$T/../.." && pwd)
RUNS=$1; OUT=$2; shift 2
IMG=${IMG:-$ROOT/bench/work/img}; WARMUP=${WARMUP:-2}
IMAGES=${IMAGES:-"d_tiny/tiny.png d_jpg/big.jpg d_png/big.png d_webp/big.webp d_jxl/big.jxl d_avif/big.avif d_heic/big.heic d_raf/big.raf"}
PROBE=$ROOT/target/release/firstframe
W=$(mktemp -d); trap 'kill $UPID 2>/dev/null; rm -rf "$W"' EXIT
# Fresh config (defaults) for every viewer; one shared, persistent shader cache.
mkdir -p "$W/cfg" "$W/data" "${XDG_CACHE_HOME:-$HOME/.cache}/rapidimg-bench"
WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_LIBINPUT_NO_DEVICES=1 \
  umbriel -c "$T/umbriel-headless.toml" > "$W/umbriel.log" 2>&1 & UPID=$!
until grep -q "running on WAYLAND_DISPLAY=" "$W/umbriel.log"; do sleep 0.2; done
WL=$(grep -o "WAYLAND_DISPLAY=wayland-[0-9]*" "$W/umbriel.log" | cut -d= -f2)
run() {  # viewer binary image warm?
  env -u DISPLAY WAYLAND_DISPLAY="$WL" XDG_CONFIG_HOME="$W/cfg" XDG_DATA_HOME="$W/data" \
    XDG_CACHE_HOME="${XDG_CACHE_HOME:-$HOME/.cache}/rapidimg-bench" RUST_LOG=warn \
    "$PROBE" --timeout-ms 8000 -- "$2" "$IMG/$3" 2>/dev/null \
    | sed "s|^{|{\"viewer\": \"$1\", \"img\": \"$3\", \"warmup\": $4, |" >> "$OUT" || true
  sleep 0.3
}
for f in $IMAGES; do cat "$IMG/$f" > /dev/null; done  # warm page cache
for v in "$@"; do for f in $IMAGES; do for _ in $(seq "$WARMUP"); do run "${v%%=*}" "${v#*=}" "$f" true; done; done; done
for i in $(seq "$RUNS"); do
  for f in $IMAGES; do
    for v in $(printf '%s\n' "$@" | shuf); do run "${v%%=*}" "${v#*=}" "$f" false; done
  done
  echo "trial $i/$RUNS done" >&2
done
python3 "$T/summarize.py" "$OUT"
