#!/usr/bin/env bash
# Differential test of two imgproxy binaries on 127.0.0.1, see diff.py.
#
# Usage: bench/diff.sh <reference-binary> <candidate-binary> [requests-file]
# Extra IMGPROXY_* variables in the environment reach both servers.
#
# The three passes of a full comparison:
#   bench/diff.sh GO RUST                                   local files, /unsafe
#   IMGPROXY_KEY=<hex> IMGPROXY_SALT=<hex> bench/diff.sh GO RUST      signed URLs
#   bench/diff.sh GO RUST bench/diff-requests-http.txt      HTTP sources
set -euo pipefail

source "$(dirname "${BASH_SOURCE[0]}")/server-env.sh"

# The HTTP sources of diff-requests-http.txt are served from 127.0.0.1.
export IMGPROXY_ALLOW_LOOPBACK_SOURCE_ADDRESSES=true

exec python3 "$BENCH_DIR/diff.py" "$1" "$2" "${3:-$BENCH_DIR/diff-requests.txt}" \
  "$BENCH_DIR/results/diff"
