#!/usr/bin/env bash
# GUI scenario on a private headless umbriel: same input, same data, a screenshot per step.
# usage: tools/guitest/run.sh BINARY OUTDIR STEPS_FILE   (see compare.sh for A/B runs)
# Compare two frontends with: run.sh A out/a; run.sh B out/b; then look at the PNG pairs.
# Input goes through tools/wldrive into this compositor only; nothing touches the session.
set -euo pipefail
T=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$T/../.." && pwd)
BIN=$(realpath "$1"); OUT=$(mkdir -p "$2" && realpath "$2"); STEPS=$3
DRIVE=$ROOT/target/release/wldrive
W=$(mktemp -d); APID=; trap 'kill ${APID:-} ${DRV_PID:-} ${UPID:-} 2>/dev/null; rm -rf "$W"' EXIT
# Disposable data: a folder of images, a sibling folder, an archive.
F=$ROOT/tests/fixtures; D=$W/data; mkdir -p "$D/photos" "$D/second" "$W/cfg" "$W/share" "$W/cache"
cp "$F/beatles-press-conference.jpg" "$D/photos/01 beatles.jpg"
cp "$F/synthetic-plasma-24mp.webp" "$D/photos/02 plasma.webp"
cp "$F/pngsuite-rgb8.png" "$D/photos/03 tiny.png"
cp "$F/shapes.svg" "$D/photos/04 shapes.svg"
cp "$F/synthetic-plasma-24mp.heic" "$D/photos/05 plasma.heic"
cp "$F/fujifilm-finepix-s5000.raf" "$D/photos/06 camera.raf"
cp "$F/test_static.avif" "$D/second/a.avif"; cp "$F/lossy_64x48.jxl" "$D/second/b.jxl"
magick -delay 50 -size 160x120 xc:red xc:lime xc:blue -loop 0 "$D/second/c anim.gif"
(cd "$D/photos" && zip -q "$D/zz archive.zip" "01 beatles.jpg" "03 tiny.png")
touch -d '2026-01-01 12:00' "$D"/photos/* "$D"/second/*  # stable info panel dates
WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_LIBINPUT_NO_DEVICES=1 \
  umbriel -c "$T/umbriel.toml" > "$W/umbriel.log" 2>&1 & UPID=$!
until grep -q "running on WAYLAND_DISPLAY=" "$W/umbriel.log"; do sleep 0.2; done
export WAYLAND_DISPLAY=$(grep -o "WAYLAND_DISPLAY=wayland-[0-9]*" "$W/umbriel.log" | cut -d= -f2)
unset DISPLAY
# One driver for the whole run: the seat must have its keyboard and pointer before the app maps.
coproc DRV { "$DRIVE"; }
read -r -u "${DRV[0]}" hello; [[ $hello == ready ]] || { echo "wldrive: $hello" >&2; exit 1; }
drive() { echo "$*" >&"${DRV[1]}"; read -r -u "${DRV[0]}" reply; [[ $reply == ok ]] || echo "$name: $* -> $reply" >> "$OUT/app.log"; }
# CONFIG=file seeds rapidimg.toml (and so arms the config watcher from the start).
[ -n "${CONFIG:-}" ] && install -Dm644 "$CONFIG" "$W/cfg/rapidimg/rapidimg.toml"
XDG_CONFIG_HOME=$W/cfg XDG_DATA_HOME=$W/share XDG_CACHE_HOME=$W/cache RUST_LOG=${RUST_LOG:-info} \
  "$BIN" "$D/photos/01 beatles.jpg" > "$OUT/app.log" 2>&1 & APID=$!
sleep 2
n=0
while IFS= read -r line; do
  [[ -z $line || $line == \#* ]] && continue
  name=${line%%:*}; cmds=${line#*:}
  IFS=';' read -ra parts <<< "$cmds"
  for c in "${parts[@]}"; do
    c=${c#"${c%%[![:space:]]*}"}; c=${c%"${c##*[![:space:]]}"}  # trim, keeping quotes
    case $c in
      sleep\ *) sleep "${c#sleep }" ;;
      sh\ *) (cd "$D" && eval "${c#sh }") ;;  # change the data mid-run (watcher tests); cwd = data dir
      "") ;;
      *) drive "$c" ;;
    esac
  done
  sleep "${SETTLE:-0.7}"
  n=$((n+1)); printf -v f '%02d-%s.png' "$n" "$name"
  if kill -0 $APID 2>/dev/null; then drive shot "$OUT/$f"; else echo "app exited before $name" >> "$OUT/app.log"; break; fi
done < "$STEPS"
sleep 1; kill -0 $APID 2>/dev/null && echo "still running at end" >> "$OUT/app.log" || echo "exited at end" >> "$OUT/app.log"
ls -R "$D" > "$OUT/data-after.txt"; cp -r "$W/cfg" "$OUT/cfg" 2>/dev/null || true
