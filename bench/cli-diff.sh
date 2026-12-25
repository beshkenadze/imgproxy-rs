#!/usr/bin/env bash
# Compares the command line behaviour of two imgproxy binaries: exit code,
# stdout and stderr for each argument list below. No server stays running:
# every case exits by itself (the bind address cannot be opened).
#
# Usage: bench/cli-diff.sh <reference-binary> <candidate-binary> [-v]
set -uo pipefail

REF="$1"
CAND="$2"
VERBOSE="${3:-}"
OUT="$(mktemp -d "${TMPDIR:-/tmp}/cli-diff.XXXXXX")"
trap 'rm -rf "$OUT"' EXIT

CASES=(
  "version" "help" "h" "--help" "-h" "-help" "--help=true" "--version" "-v" "--bogus" "--bogus=1" "-"
  "bogus" "--" "-- version"
  "help health" "help version" "help help" "help bogus" "h health"
  "health --help" "health -h" "health --bogus" "health bogus"
  "version --help" "version -h" "version --bogus" "version bogus" "version help"
  "--help version" "-h health"
  "bogus --help" "bogus -h" "bogus --invalid" "bogus -- --help" "-1" "-1 --help" "--help --bogus"
  "--bogus --help" "-x -h" "version help bogus" "health help bogus" "version help version"
  "health help help" "version bogus --help" "version --help --bogus" "version --bogus --help"
  "help version --bogus" "help bogus --x" "help --help" "version -1" "health -- -h" "--help=false -h"
  "--help=0 version" "version --help=false --bogus"
  "--help version help" "version help help help" "h h" "health h" "help health help" "help -1"
  "help help bogus" "help version bogus" "--help -1" "--bogus -1" "bogus -x" "version bogus -x"
  "health bogus -x" "-h=1x" "bogus --help=zzz" "version h bogus" "bogus version --help"
  "bogus -1 --help" "-- --help" "--help= " "-hh" "--h" "version --h" "health help -h" "version help --x"
  "help health --help" "-h version -x" "version -h help" "h version help" "--help health help help"
)

# Address cases: "<environment>|<arguments>". Every address is one that
# cannot be opened, so the server case exits and the health case fails.
LONG_SOCKET="/tmp/$(printf 'a%.0s' {1..145})"
ENV_CASES=(
  "IMGPROXY_NETWORK=tcp4 IMGPROXY_BIND=localhost:1|"
  "IMGPROXY_NETWORK=tcp4 IMGPROXY_BIND=localhost:1|health"
  "IMGPROXY_BIND=localhost:1|health"
  "IMGPROXY_BIND=:1|health"
  "IMGPROXY_NETWORK=tcp6 IMGPROXY_BIND=:1|health"
  "IMGPROXY_BIND=[::1]:1|"
  "IMGPROXY_BIND=[::1]:1|health"
  "IMGPROXY_BIND=127.0.0.1:65536|"
  "IMGPROXY_BIND=127.0.0.1:65536|health"
  "IMGPROXY_BIND=127.0.0.1:abc|"
  "IMGPROXY_BIND=127.0.0.1:abc|health"
  "IMGPROXY_BIND=127.0.0.1:-1|"
  "IMGPROXY_BIND=127.0.0.1|"
  "IMGPROXY_BIND=127.0.0.1|health"
  "IMGPROXY_BIND=[::1|"
  "IMGPROXY_BIND=::1:1|health"
  "IMGPROXY_BIND=256.0.0.1:1|"
  "IMGPROXY_BIND=256.0.0.1:1|health"
  "IMGPROXY_NETWORK=bogus|"
  "IMGPROXY_NETWORK=bogus|health"
  "IMGPROXY_NETWORK=tcp4 IMGPROXY_BIND=[::1]:1|"
  "IMGPROXY_NETWORK=tcp4 IMGPROXY_BIND=[::1]:1|health"
  "IMGPROXY_NETWORK=tcp6 IMGPROXY_BIND=127.0.0.1:1|"
  "IMGPROXY_NETWORK=tcp6 IMGPROXY_BIND=127.0.0.1:1|health"
  "IMGPROXY_NETWORK=unix IMGPROXY_BIND=$LONG_SOCKET|"
  "IMGPROXY_NETWORK=unix IMGPROXY_BIND=$LONG_SOCKET|health"
  "IMGPROXY_NETWORK=unix IMGPROXY_BIND=/nonexistent-imgproxy-dir/s|"
  "IMGPROXY_NETWORK=unix IMGPROXY_BIND=/nonexistent-imgproxy-dir/s|health"
  "IMGPROXY_NETWORK=unix IMGPROXY_BIND=|health"
  "IMGPROXY_PATH_PREFIX=/p IMGPROXY_BIND=127.0.0.1:1|health"
  "IMGPROXY_NETWORK=tcp4 IMGPROXY_BIND=127.0.0.1:abc|"
  "IMGPROXY_NETWORK=tcp6 IMGPROXY_BIND=[::1]:abc|health"
  "IMGPROXY_BIND=127.0.0.1:+1|health"
  "IMGPROXY_BIND=127.0.0.1:-0|health"
  "IMGPROXY_BIND=0.0.0.0:1|health"
  "IMGPROXY_BIND=[::]:1|health"
  "IMGPROXY_NETWORK=tcp4 IMGPROXY_BIND=:1|health"
  "IMGPROXY_BIND=127.0.0.1:|health"
  "IMGPROXY_BIND=:|health"
  "IMGPROXY_BIND=nosuchhost.invalid:1|"
  "IMGPROXY_BIND=nosuchhost.invalid:1|health"
  "IMGPROXY_NETWORK=unixpacket IMGPROXY_BIND=/nonexistent-imgproxy-dir/s|health"
  "IMGPROXY_NETWORK=tcp4 IMGPROXY_BIND=[::]:1|health"
  "IMGPROXY_NETWORK=tcp6 IMGPROXY_BIND=[::]:1|health"
  "IMGPROXY_NETWORK=tcp4 IMGPROXY_BIND=[::ffff:127.0.0.1]:1|"
  "IMGPROXY_NETWORK=tcp4 IMGPROXY_BIND=[::ffff:127.0.0.1]:1|health"
  "IMGPROXY_BIND=[::ffff:127.0.0.1]:1|"
  "IMGPROXY_BIND=[::ffff:127.0.0.1]:1|health"
  "IMGPROXY_NETWORK=tcp6 IMGPROXY_BIND=[::ffff:127.0.0.1]:1|health"
)

run() { # run <binary> <prefix> <environment> <args...>
  local bin="$1" prefix="$2" vars="$3"
  shift 3
  # shellcheck disable=SC2086
  env -i PATH="$PATH" IMGPROXY_BIND=127.0.0.1:1 $vars timeout 20 "$bin" "$@" >"$prefix.out" 2>"$prefix.err"
  echo $? >"$prefix.code"
  # The time of a log line differs from run to run, and so does the order of
  # the values that Go lists for an enum: it walks a map.
  perl -pi -e 's/time="[^"]*"/time="T"/; s/\(format: ([^)]*)\)/"(format: " . join("|", sort split(m{\|}, $1)) . ")"/e' \
    "$prefix.out" "$prefix.err"
}

fail=0
compare() { # compare <environment> <args>
  local vars="$1" args="$2"
  # shellcheck disable=SC2086
  run "$REF" "$OUT/ref" "$vars" $args
  # shellcheck disable=SC2086
  run "$CAND" "$OUT/cand" "$vars" $args
  verdict=same
  for part in code out err; do
    cmp -s "$OUT/ref.$part" "$OUT/cand.$part" || verdict="DIFF($part)"
  done
  [[ "$verdict" == same ]] || fail=$((fail + 1))
  printf '%-18s exit %s/%s  %s\n' "${vars:+$vars | }$args" "$(cat "$OUT/ref.code")" "$(cat "$OUT/cand.code")" "$verdict"
  if [[ "$verdict" != same && -n "$VERBOSE" ]]; then
    diff <(cat "$OUT/ref.out" "$OUT/ref.err") <(cat "$OUT/cand.out" "$OUT/cand.err") | head -20
  fi
}

for args in "${CASES[@]}"; do
  compare "" "$args"
done
for case in "${ENV_CASES[@]}"; do
  compare "${case%%|*}" "${case#*|}"
done
echo "$((${#CASES[@]} + ${#ENV_CASES[@]})) cases, $fail differ"
exit $((fail > 0))
