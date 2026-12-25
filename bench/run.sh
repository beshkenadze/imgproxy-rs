#!/usr/bin/env bash
# Benchmarks one imgproxy-compatible binary with the upstream k6 script.
#
# Usage: bench/run.sh <binary> <label> [runs=3]
# Env:   BENCH_PORT (18082), BENCH_VUS (20), BENCH_ITERATIONS (3000),
#        BENCH_GROUPS (comma-separated urls.json groups, default all),
#        K6_SCRIPT (../../imgproxy/k6/index.js)
#
# Every run starts a fresh server on 127.0.0.1, warms it up, measures, and
# stops it with SIGINT. Results land in bench/results/<label>/.
#
# Run it outside a sandbox: `time -l` needs sysctl for the peak RSS.
set -euo pipefail
# Job control gives the server its own process group, so it can be signalled
# through `time`, which ignores SIGINT itself and then reports the rusage.
set -m

source "$(dirname "${BASH_SOURCE[0]}")/server-env.sh"
BIN="$1"
LABEL="$2"
RUNS="${3:-3}"
PORT="${BENCH_PORT:-18082}"
VUS="${BENCH_VUS:-20}"
ITERATIONS="${BENCH_ITERATIONS:-3000}"
K6_SCRIPT="${K6_SCRIPT:-$BENCH_DIR/../../imgproxy/k6/index.js}"
OUT="$BENCH_DIR/results/$LABEL"

mkdir -p "$OUT"

export IMGPROXY_BIND="127.0.0.1:$PORT"

k6_run() {
  k6 run --quiet --no-usage-report --no-color \
    --vus "$VUS" --iterations "$1" \
    --summary-trend-stats 'avg,min,med,p(95),p(99),max' \
    -e URLS_PATH="$BENCH_DIR/urls.json" \
    -e URL_GROUPS="${BENCH_GROUPS:-}" \
    -e URL_PREFIX="http://127.0.0.1:$PORT/unsafe" \
    "${@:2}" "$K6_SCRIPT"
}

port_open() { (exec 3<>"/dev/tcp/127.0.0.1/$PORT") 2>/dev/null; }

if port_open; then
  echo "port $PORT is already in use" >&2
  exit 1
fi
if [[ "$(/usr/bin/time -l true 2>&1)" != *"maximum resident set size"* ]]; then
  echo "/usr/bin/time -l cannot read rusage here (sandboxed?)" >&2
  exit 1
fi

TIME_PID=""
stop_server() {
  [ -n "$TIME_PID" ] || return 0
  kill -INT -- "-$TIME_PID" 2>/dev/null || true
  wait "$TIME_PID" 2>/dev/null || true
  TIME_PID=""
}
trap stop_server EXIT

for run in $(seq 1 "$RUNS"); do
  sysctl -n vm.loadavg >"$OUT/run-$run.load"
  /usr/bin/time -l "$BIN" >"$OUT/run-$run.server.log" 2>&1 &
  TIME_PID=$!

  for _ in $(seq 1 100); do
    port_open && break
    kill -0 "$TIME_PID" 2>/dev/null || { cat "$OUT/run-$run.server.log" >&2; exit 1; }
    sleep 0.1
  done

  k6_run 300 >/dev/null 2>&1
  k6_run "$ITERATIONS" --summary-export "$OUT/run-$run.json" >"$OUT/run-$run.k6.log" 2>&1

  stop_server
  echo "run $run/$RUNS done"
done
