# Environment shared by every benchmark and differential run, for both
# binaries. Source it; the caller adds IMGPROXY_BIND.
BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

export IMGPROXY_LOCAL_FILESYSTEM_ROOT="$BENCH_DIR/images"
export IMGPROXY_WATERMARK_PATH="$BENCH_DIR/images/watermark.png"
export IMGPROXY_LOG_LEVEL=warn
