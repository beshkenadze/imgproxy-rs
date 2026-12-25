#!/usr/bin/env bash
# Builds bench/images/meta: small images that carry metadata, for the metadata
# pass of the differential test (diff-requests-meta.txt, written here too).
# Needs: vips, exiftool, and bench/images from prepare-images.sh.
#
#   xmp-<case>.jpg   one per XMP packet of crates/processing/testdata/xmp
#   all.jpg/png/webp XMP, IPTC, EXIF and an ICC profile set with exiftool
set -euo pipefail

BENCH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUT="$BENCH_DIR/images/meta"
XMP_DIR="$BENCH_DIR/../crates/processing/testdata/xmp"
ICC="/System/Library/ColorSync/Profiles/Display P3.icc"

rm -rf "$OUT"
mkdir -p "$OUT"

vips thumbnail "$BENCH_DIR/images/photo-small.jpg" "$OUT/base.jpg[Q=80,keep=none]" 64

python3 - "$OUT" "$XMP_DIR" "$BENCH_DIR/diff-requests-meta.txt" <<'PY'
import pathlib, sys

out, xmp_dir, requests = (pathlib.Path(a) for a in sys.argv[1:4])
base = (out / "base.jpg").read_bytes()
assert base[:2] == b"\xff\xd8"
lines = ["# XMP packets: defaults (strip, keep copyright), keep all, strip all"]
for packet in sorted(xmp_dir.glob("*.xmp")):
    payload = b"http://ns.adobe.com/xap/1.0/\x00" + packet.read_bytes()
    assert len(payload) + 2 <= 0xFFFF, packet
    # An APP1 segment right after SOI holds the packet as it is, valid or not.
    segment = b"\xff\xe1" + (len(payload) + 2).to_bytes(2, "big") + payload
    name = f"xmp-{packet.stem}.jpg"
    (out / name).write_bytes(base[:2] + segment + base[2:])
    lines.append(f"/unsafe/rs:fit:32:32/plain/local:///meta/{name}")
    lines.append(f"/unsafe/rs:fit:32:32/sm:0/plain/local:///meta/{name}")
    lines.append(f"/unsafe/rs:fit:32:32/kcr:0/plain/local:///meta/{name}")
lines.append("# XMP, IPTC, EXIF and ICC together, to every format that keeps metadata")
for src in ("all.jpg", "all.png", "all.webp"):
    for opts in ("", "/sm:0", "/kcr:0", "/sm:0/scp:0", "/scp:0", "/sm:0/icc:0"):
        for ext in ("jpg", "png", "webp", "avif", "tiff"):
            lines.append(f"/unsafe/rs:fit:32:32{opts}/plain/local:///meta/{src}@{ext}")
requests.write_text("\n".join(lines) + "\n")
PY

cp "$OUT/base.jpg" "$OUT/all.jpg"
exiftool -q -overwrite_original \
  -XMP-dc:Rights="(c) bench" -XMP-dc:Creator="Bench Author" -XMP-dc:Title="A title" \
  -XMP-dc:Publisher="Bench Press" -XMP-xmpRights:Marked=True -XMP-xmpRights:WebStatement="https://example.com/rights" \
  -XMP-xmp:CreatorTool="bench" -XMP-photoshop:Credit="Credit line" -XMP-cc:License="https://creativecommons.org/licenses/by/4.0/" \
  -IPTC:CopyrightNotice="(c) bench iptc" -IPTC:By-line="Bench Author" -IPTC:Credit="Credit line" \
  -IPTC:Keywords="one" -IPTC:Keywords="two" -IPTC:Caption-Abstract="A caption" \
  -EXIF:Copyright="(c) bench exif" -EXIF:Artist="Bench Author" -EXIF:Make="BenchCam" -EXIF:Orientation#=6 \
  "-icc_profile<=$ICC" \
  "$OUT/all.jpg"
vips copy "$OUT/all.jpg" "$OUT/all.png"
vips copy "$OUT/all.jpg" "$OUT/all.webp[Q=80]"
rm "$OUT/base.jpg"

ls "$OUT" | wc -l
