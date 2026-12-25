#!/usr/bin/env bash
# Builds the benchmark source images in bench/images from a macOS wallpaper.
# Needs: vips, magick. Re-running overwrites the images.
set -euo pipefail

BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT="$BENCH_DIR/images"
SRC="${1:-/System/Library/Desktop Pictures/Radial Sky Blue.heic}"
LOGO="${2:-$BENCH_DIR/../../imgproxy/logo.svg}"

mkdir -p "$OUT"
FRAMES="$(mktemp -d "${TMPDIR:-/tmp}/bench-frames.XXXXXX")"
trap 'rm -rf "$FRAMES"' EXIT

thumb() { vips thumbnail "$SRC" "$OUT/$1" "$2" --height "$3" --crop centre; }

thumb "photo-12mp.jpg[Q=90,keep=none]" 4032 3024
thumb "photo-2mp.jpg[Q=90,keep=none]" 1920 1280
thumb "photo-small.jpg[Q=85,keep=none]" 640 427
thumb "photo-2mp.png[keep=none]" 1920 1280
thumb "photo-2mp.webp[Q=85,keep=none]" 1920 1280

# 24-frame animated GIF: a 480x320 window sliding over the 2MP photo.
for i in $(seq 0 23); do
  vips extract_area "$OUT/photo-2mp.jpg" "$FRAMES/$(printf '%02d' "$i").png" $((i * 40)) $((i * 20)) 480 320
done
magick -delay 5 -loop 0 "$FRAMES"/*.png "$OUT/anim.gif"

magick -size 256x256 xc:none -fill 'rgba(255,96,0,0.6)' -draw 'circle 128,128 128,24' "$OUT/watermark.png"

cp "$LOGO" "$OUT/logo.svg"

ls -la "$OUT"
