#!/usr/bin/env bash
# Writes the output image of every case of the Go `processing` tests to
# testdata/go-reference/, named <Go test name>_<key>.<ext> with `/` as `_`.
# The Rust tests compare their output with these files.
#
# The Go tests compare a SHA-256 of the decoded pixels with hashes stored in
# the Go repository, which come from the libvips build of the upstream Docker
# image. With Homebrew libvips 8.19.0 on this machine 567 of 600 cases match
# them exactly and 33 do not (TestProcessing 15, TestColorspace 11,
# TestWatermark 3, TestFlatten 2, TestPadding 1, TestApplyFilters 1),
# so `go test` reports failures here. The Rust tests compare with the images
# that the Go code produces with the same libvips, not with the stored hashes.
#
# Usage: crates/processing/testdata/gen-go-reference.sh
# Env:   IMGPROXY_GO_SRC (/Volumes/DATA/imgproxy)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../../.." && pwd)"
GO_SRC="${IMGPROXY_GO_SRC:-/Volumes/DATA/imgproxy}"
OUT="$HERE/go-reference"

if [[ "$(uname)" == Darwin ]]; then
  # The local setup: env.sh keeps the Go caches on /Volumes/DATA, and Homebrew
  # builds libvips without the deprecated vips7compat.h header. CI runs this
  # script in the build image of imgproxy, which needs neither.
  source "$ROOT/env.sh"
  export CGO_CFLAGS="-O2 -g -I$ROOT/bench/shim"
fi

rm -rf -- "$OUT"
mkdir -p "$OUT"

cd "$GO_SRC"
TEST_SAVE_TMP_IMAGES_PATH="$OUT" go test ./processing/ -count=1 >"$OUT/go-test.log" 2>&1 || true

echo "$(find "$OUT" -type f ! -name go-test.log | wc -l | tr -d ' ') reference images in $OUT"
grep -E '^(ok|FAIL|---)' "$OUT/go-test.log" | sort | uniq -c | sort -rn | head -5
