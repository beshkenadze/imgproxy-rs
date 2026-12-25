#!/usr/bin/env bash
# Prints a markdown summary of bench/results/<label> for each label given.
# Per-group numbers are the median across runs; min is the minimum.
#
# Usage: bench/summarize.sh <label> [<label>...]
set -euo pipefail

BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

for label in "$@"; do
  dir="$BENCH_DIR/results/$label"
  echo "### $label"
  echo
  jq -s -r '
    def median: sort | .[length / 2 | floor];
    "- requests/s per run: \(map(.metrics.http_reqs.rate | . * 10 | round / 10) | join(", "))",
    "- failed checks: \(map(.metrics.checks.fails) | add) of \(map(.metrics.checks.passes + .metrics.checks.fails) | add)"
  ' "$dir"/run-*.json
  # The server also serves 300 warm-up requests in every run.
  requests=$(jq -s 'map(.metrics.http_reqs.count + 300) | add' "$dir"/run-*.json)
  awk -v requests="$requests" '
       /maximum resident set size/ { if ($1 > rss) rss = $1 }
       / real / { total += $3 + $5; sep = (n++ ? ", " : "")
                  cpu = cpu sprintf("%s%.1f", sep, $3 + $5); sys = sys sprintf("%s%.1f", sep, $5) }
       /involuntary context switches/ { ics = ics sprintf("%s%.2f", (m++ ? ", " : ""), $1 / 1e6) }
       END { printf "- server CPU per request (user+sys): %.1f ms\n- peak RSS: %.0f MB\n", total / requests * 1000, rss / 1048576
             printf "- server CPU seconds per run (user+sys): %s\n- of them system: %s\n", cpu, sys
             printf "- involuntary context switches per run, millions: %s\n", ics }' "$dir"/run-*.server.log
  echo "- load average (1 min) before each run: $(awk '{ printf "%s%s", (n++ ? ", " : ""), $2 }' "$dir"/run-*.load)"
  echo
  echo "| group | median ms | p95 ms | min ms | body KB |"
  echo "|---|---:|---:|---:|---:|"
  jq -s -r '
    def median: sort | .[length / 2 | floor];
    def r: . * 10 | round / 10;
    . as $runs
    | [$runs[0].metrics | keys[] | select(startswith("http_req_duration_")) | ltrimstr("http_req_duration_")]
    | .[] as $g
    | [$runs[].metrics["http_req_duration_" + $g]] as $d
    | "| \($g) | \($d | map(.med) | median | r) | \($d | map(.["p(95)"]) | median | r) | \($d | map(.min) | min | r) | \([$runs[].metrics["http_res_body_size_" + $g].med] | median | r) |"
  ' "$dir"/run-*.json
  echo
done
