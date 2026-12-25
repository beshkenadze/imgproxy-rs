#!/usr/bin/env bash
# Runs a command on this checkout in the toolchain stage of docker/Dockerfile,
# the way CI does:
#
#   docker build --target toolchain -t imgproxy-rs-toolchain -f docker/Dockerfile .
#   docker/toolchain-run.sh cargo test --workspace --locked
#
# Env: TOOLCHAIN_IMAGE     the image to run (imgproxy-rs-toolchain)
#      TOOLCHAIN_RUN_ARGS  more arguments for `docker run`, like
#                          "--cpus 6 --memory 12g"
#      IMGPROXY_GO_SRC     a checkout of imgproxy, mounted read-only for
#                          crates/processing/testdata/gen-go-reference.sh
#
# Build output goes to target/toolchain, apart from the builds of the host;
# downloads and the Go caches go to .cache/toolchain.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CACHE="$ROOT/.cache/toolchain"
mkdir -p "$CACHE"/{registry,go-mod,go-build}

args=(
  --rm
  -v "$ROOT:/app"
  -v "$CACHE/registry:/usr/local/cargo/registry"
  -v "$CACHE/go-mod:/cache/go-mod"
  -v "$CACHE/go-build:/cache/go-build"
  -e CARGO_TARGET_DIR=/app/target/toolchain
  -e CARGO_INCREMENTAL=0
  -e CARGO_TERM_COLOR
  -e GOMODCACHE=/cache/go-mod
  -e GOCACHE=/cache/go-build
  -e GOFLAGS=-buildvcs=false
  -w /app
)
if [[ -n "${IMGPROXY_GO_SRC:-}" ]]; then
  args+=(-v "$IMGPROXY_GO_SRC:/imgproxy-go:ro" -e IMGPROXY_GO_SRC=/imgproxy-go)
fi

# shellcheck disable=SC2086 # TOOLCHAIN_RUN_ARGS holds several arguments
exec docker run "${args[@]}" ${TOOLCHAIN_RUN_ARGS:-} "${TOOLCHAIN_IMAGE:-imgproxy-rs-toolchain}" "$@"
