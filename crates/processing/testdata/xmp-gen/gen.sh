#!/usr/bin/env bash
# Writes testdata/xmp/*.xmp and what Go stripXMP makes of them, *.stripped.
#
# Usage: crates/processing/testdata/xmp-gen/gen.sh [output directory]
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT="${1:-$HERE/../xmp}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"

source "$HERE/../../../../env.sh"

cd "$HERE"
python3 packets.py "$OUT"
go run . "$OUT" "$OUT"
