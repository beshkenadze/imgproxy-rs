# Source this before any cargo / go / bench command in this project:
#   source /Volumes/DATA/imgproxy-rs/env.sh
#
# It keeps every cache, download and temporary file on /Volumes/DATA, so that
# nothing lands on the internal disk, and points pkg-config at Homebrew's
# keg-only libarchive, which libvips requires.
IMGPROXY_RS_ROOT=/Volumes/DATA/imgproxy-rs
IMGPROXY_RS_CACHE="$IMGPROXY_RS_ROOT/.cache"

mkdir -p "$IMGPROXY_RS_CACHE"/{cargo-home,go-mod,go-build,tmp}

export CARGO_HOME="$IMGPROXY_RS_CACHE/cargo-home"
export GOMODCACHE="$IMGPROXY_RS_CACHE/go-mod"
export GOCACHE="$IMGPROXY_RS_CACHE/go-build"
export TMPDIR="$IMGPROXY_RS_CACHE/tmp"
export PKG_CONFIG_PATH="/opt/homebrew/opt/libarchive/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
