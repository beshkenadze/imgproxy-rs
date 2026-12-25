#!/usr/bin/env bash
# Benchmarks two binaries in alternating runs, so that the load of a shared
# machine falls on both alike, then prints both summaries.
#
# Usage: bench/compare.sh <binary-a> <label-a> <binary-b> <label-b> [rounds=3]
# Env:   the same as bench/run.sh. BENCH_PORT, BENCH_VUS and the server
#        settings of bench/server-env.sh are identical for both binaries.
set -euo pipefail

BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_A="$1" LABEL_A="$2" BIN_B="$3" LABEL_B="$4" ROUNDS="${5:-3}"

for label in "$LABEL_A" "$LABEL_B"; do
  rm -rf -- "$BENCH_DIR/results/$label"
  mkdir -p "$BENCH_DIR/results/$label"
done

# run.sh numbers its runs from 1, so every round goes to a scratch label and
# its files are renamed to the round number.
one_round() { # <binary> <label> <round>
  local tmp="$2.round"
  rm -rf -- "$BENCH_DIR/results/$tmp"
  "$BENCH_DIR/run.sh" "$1" "$tmp" 1 >/dev/null
  for f in "$BENCH_DIR/results/$tmp"/run-1.*; do
    mv "$f" "$BENCH_DIR/results/$2/run-$3.${f##*/run-1.}"
  done
  rmdir "$BENCH_DIR/results/$tmp"
}

for round in $(seq 1 "$ROUNDS"); do
  one_round "$BIN_A" "$LABEL_A" "$round"
  one_round "$BIN_B" "$LABEL_B" "$round"
  echo "round $round/$ROUNDS done" >&2
done

"$BENCH_DIR/summarize.sh" "$LABEL_A" "$LABEL_B"
