#!/usr/bin/env bash
# Every pass of the differential test, one summary line per pass.
#
# Usage: bench/diff-all.sh <reference-binary> <candidate-binary>
#
# "same" is byte-identical (status, headers, body). "pixel-identical" means
# the bytes differ and the pixels do not: look at the metadata of the saved
# pair in bench/results/diff before accepting it.
set -uo pipefail

BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REF="$1"
CAND="$2"
LOG="$BENCH_DIR/results/diff-all"
mkdir -p "$LOG"

pass() { # pass <name> <requests file> [VAR=value ...]
  local name="$1" file="$2"
  shift 2
  env "$@" "$BENCH_DIR/diff.sh" "$REF" "$CAND" "$BENCH_DIR/$file" >"$LOG/$name.txt" 2>&1
  printf '%-7s %s | %s\n' "$name" \
    "$(grep ' requests: ' "$LOG/$name.txt" || echo "FAILED, see $LOG/$name.txt")" \
    "$(grep '^reference statuses' "$LOG/$name.txt")"
  grep '^MISMATCH' "$LOG/$name.txt" | cut -c1-160
}

# A pass where every answer is an error proves nothing: read the statuses.
shasum -a 256 "$REF" "$CAND" | tee "$LOG/binaries.txt"

pass main diff-requests.txt
pass signed diff-requests.txt IMGPROXY_KEY=736563726574 IMGPROXY_SALT=68656c6c6f
pass http diff-requests-http.txt
pass bench diff-requests-bench.txt
pass edge diff-requests-edge.txt
pass meta diff-requests-meta.txt
