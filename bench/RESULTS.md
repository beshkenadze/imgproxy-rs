# Benchmark results

Method: `bench/run.sh <binary> <label>` starts the binary on `127.0.0.1`, warms it up with 300 requests and
measures it with the upstream `k6/index.js` over `bench/urls.json` (12 URL groups, sources read from the
local filesystem, so no network is involved). `bench/compare.sh` runs two binaries in alternating runs, each
run on a fresh process, so that the load of the machine falls on both alike. `c20` is 20 concurrent clients
and 3000 requests per run, `c1` is one client and 400 requests per run. Both binaries get the same
environment (`bench/server-env.sh`) and the same defaults: 20 workers, libvips concurrency 1.

Environment: Apple M1 Max (8P+2E), 32 GB, macOS 27.2, Homebrew libvips 8.19.0, k6 2.4.0.

## Go original against the Rust port (25 Dec 2026, final build)

Go: imgproxy 4.0.28, commit 5fea4fb, Go 1.27.4 (sha256 e26fd3679a4c79b2). Rust: this repository, release
build with thin LTO (sha256 bdf73075f8910b15). The two binaries answer all 825 requests of
`bench/diff-all.sh` with the same bytes, the 12 benchmark URLs among them. Each mode has three alternating
rounds, with the Rust binary first in each round. The load average was 6 to 7 before the first run. The runs with
20 clients raise it themselves.

| | Go, 1 client | Rust, 1 client | Go, 20 clients | Rust, 20 clients |
|---|---:|---:|---:|---:|
| requests/s per run | 26.5, 26.3, 26.7 | 26.4, 26.6, 26.5 | 106.7, 112.6, 111.0 | 108.2, 110.3, 113.0 |
| failed checks | 0 of 1200 | 0 of 1200 | 0 of 9000 | 0 of 9000 |
| server CPU per request, user+sys | 40.8 ms | 40.4 ms | 69.0 ms | 68.0 ms |
| system CPU per run | 1.8 to 1.9 s | 1.5 to 1.6 s | 13.3 to 14.1 s | 12.6 to 13.8 s |
| involuntary context switches per run | 0.33 to 0.36 M | 0.29 to 0.33 M | 1.25 to 1.32 M | 1.34 to 1.68 M |
| peak RSS per run | 135, 137, 136 MB | 85, 85, 83 MB | 497, 521, 499 MB | 394, 399, 394 MB |

Reading:

- Scope: every source of this benchmark is a local file. Sources fetched over HTTP were not benchmarked.
- Throughput and CPU time are the same: the differences are smaller than the spread between runs. The time
  goes to the same libvips calls in both.
- With one client the port needs less memory, 85 MB against 137 MB, in both comparisons. With 20 clients
  this build peaked at 394 to 399 MB against 497 to 521 MB. The build before the read buffer (next section)
  peaked at 470 to 564 MB, so take the 20-client figure as measured for this build only.
- Median latency per image group (tables below): within 7 % with one client and within 11 % with 20
  clients, in both directions. Two exceptions with one client: `gif_anim`, 22.0 ms against 25.8 ms in
  favour of the port (the p95 is equal), and `raw` below.
- The p95 with 20 clients moves by 20 to 40 % from run to run for the short groups, and the ranges of the
  two binaries overlap. Per run, Go then Rust: `webp_blur_to_jpg` 214/168/180 against 174/242/211 ms,
  `gif_anim` 168/148/174 against 210/188/149 ms, `svg_to_png` 112/83/81 against 83/96/92 ms.
- `raw` (a 64 KB file streamed through without processing) is slower in the port: 0.5 ms against 0.3 ms
  with one client, 1.1 ms against 0.5 ms with 20. Every `tokio::fs` operation (open, stat, read, seek) is
  a round trip to the blocking thread pool, and Go makes plain system calls.
- On byte equality: this run of `bench/diff-all.sh` gave 825 identical answers of 825. Earlier runs had up
  to 3 TIFF answers with different bytes and the same pixels. That is not a difference of the port: two
  runs of the Go binary against itself differ in the same way.

### cmp2-rs-c1

- requests/s per run: 26.4, 26.6, 26.5
- failed checks: 0 of 1200
- server CPU per request (user+sys): 40.4 ms
- peak RSS: 85 MB
- server CPU seconds per run (user+sys): 28.3, 28.2, 28.3
- of them system: 1.6, 1.5, 1.6
- involuntary context switches per run, millions: 0.33, 0.29, 0.32
- load average (1 min) before each run: 7.00, 6.04, 6.14

| group | median ms | p95 ms | min ms | body KB |
|---|---:|---:|---:|---:|
| gif_anim | 22 | 26.1 | 20.5 | 33.7 |
| jpg_complex | 51.2 | 53.8 | 46.9 | 38.1 |
| jpg_fill_smart | 17.6 | 18.5 | 15.5 | 30.8 |
| jpg_fit | 37.6 | 39.3 | 34.7 | 77.9 |
| jpg_small | 3.2 | 3.5 | 2.7 | 9.5 |
| jpg_to_avif | 35 | 36 | 31.5 | 12.4 |
| jpg_to_webp | 122.8 | 126.5 | 112.5 | 84 |
| png | 67.9 | 70 | 63.1 | 240.4 |
| png_to_jpg_extend | 33.9 | 35.2 | 30.9 | 52.7 |
| raw | 0.5 | 0.6 | 0.4 | 63.9 |
| svg_to_png | 11.2 | 11.7 | 10.4 | 7.3 |
| webp_blur_to_jpg | 18.9 | 19.5 | 17.2 | 16.9 |

### cmp2-go-c1

- requests/s per run: 26.5, 26.3, 26.7
- failed checks: 0 of 1200
- server CPU per request (user+sys): 40.8 ms
- peak RSS: 137 MB
- server CPU seconds per run (user+sys): 28.6, 28.6, 28.4
- of them system: 1.9, 1.9, 1.8
- involuntary context switches per run, millions: 0.35, 0.36, 0.33
- load average (1 min) before each run: 6.64, 6.25, 6.11

| group | median ms | p95 ms | min ms | body KB |
|---|---:|---:|---:|---:|
| gif_anim | 25.8 | 26.4 | 23.1 | 33.7 |
| jpg_complex | 51.3 | 53.9 | 47.4 | 38.1 |
| jpg_fill_smart | 17.2 | 18.2 | 15.5 | 30.8 |
| jpg_fit | 37.6 | 39.1 | 34.6 | 77.9 |
| jpg_small | 3 | 3.3 | 2.5 | 9.5 |
| jpg_to_avif | 34.5 | 35.8 | 31.5 | 12.4 |
| jpg_to_webp | 122 | 126.2 | 112.6 | 84 |
| png | 67.2 | 70.2 | 63.3 | 240.4 |
| png_to_jpg_extend | 33.9 | 35.8 | 30.5 | 52.7 |
| raw | 0.3 | 0.4 | 0.2 | 63.9 |
| svg_to_png | 10.7 | 11.4 | 10.1 | 7.3 |
| webp_blur_to_jpg | 19.2 | 19.7 | 17.7 | 16.9 |

### cmp2-rs-c20

- requests/s per run: 108.2, 110.3, 113
- failed checks: 0 of 9000
- server CPU per request (user+sys): 68.0 ms
- peak RSS: 399 MB
- server CPU seconds per run (user+sys): 215.9, 228.0, 229.2
- of them system: 12.6, 13.6, 13.8
- involuntary context switches per run, millions: 1.68, 1.41, 1.34
- load average (1 min) before each run: 6.31, 38.20, 46.81

| group | median ms | p95 ms | min ms | body KB |
|---|---:|---:|---:|---:|
| gif_anim | 80 | 188.3 | 41.7 | 33.7 |
| jpg_complex | 205.6 | 356.4 | 81.5 | 38.1 |
| jpg_fill_smart | 79.8 | 195 | 20.1 | 30.8 |
| jpg_fit | 223.9 | 334.8 | 49.4 | 77.9 |
| jpg_small | 16.1 | 61.8 | 3.1 | 9.5 |
| jpg_to_avif | 100.2 | 203.9 | 44.3 | 12.4 |
| jpg_to_webp | 551.7 | 768.1 | 205.1 | 84 |
| png | 223.1 | 330 | 76.2 | 240.4 |
| png_to_jpg_extend | 207.4 | 316.5 | 48.8 | 52.7 |
| raw | 1.1 | 2.8 | 0.4 | 63.9 |
| svg_to_png | 30 | 92.3 | 10.8 | 7.3 |
| webp_blur_to_jpg | 80.7 | 210.5 | 23.3 | 16.9 |

### cmp2-go-c20

- requests/s per run: 106.7, 112.6, 111
- failed checks: 0 of 9000
- server CPU per request (user+sys): 69.0 ms
- peak RSS: 521 MB
- server CPU seconds per run (user+sys): 226.1, 229.0, 227.5
- of them system: 13.3, 14.1, 14.1
- involuntary context switches per run, millions: 1.32, 1.25, 1.25
- load average (1 min) before each run: 23.88, 45.92, 46.28

| group | median ms | p95 ms | min ms | body KB |
|---|---:|---:|---:|---:|
| gif_anim | 83.6 | 168 | 41.6 | 33.7 |
| jpg_complex | 218.5 | 365.3 | 88.6 | 38.1 |
| jpg_fill_smart | 89.9 | 205.4 | 25.9 | 30.8 |
| jpg_fit | 224.5 | 334.2 | 42.9 | 77.9 |
| jpg_small | 16.3 | 59.4 | 3.3 | 9.5 |
| jpg_to_avif | 95 | 203.1 | 52.2 | 12.4 |
| jpg_to_webp | 533.9 | 743.6 | 217.4 | 84 |
| png | 226.5 | 323.1 | 94.5 | 240.4 |
| png_to_jpg_extend | 204.5 | 315.9 | 51 | 52.7 |
| raw | 0.5 | 2.1 | 0.2 | 63.9 |
| svg_to_png | 31.8 | 82.5 | 14.9 | 7.3 |
| webp_blur_to_jpg | 85.5 | 180.1 | 31.8 | 16.9 |

## The first comparison, before the read buffer of the file source

The first build of the port (sha256 469818149db44a1f) was measured the same way, Go first in each round.
Raw data: `results/cmp-*`, summaries: `results/compare/c1.md` and `c20.md`.

| | Go, 1 client | Rust, 1 client | Go, 20 clients | Rust, 20 clients |
|---|---:|---:|---:|---:|
| requests/s per run | 26.7, 26.9, 26.6 | 26.7, 26.7, 26.6 | 113.8, 110.0, 99.8 | 94.3, 85.3, 84.2 |
| server CPU per request, user+sys | 40.5 ms | 45.3 ms | 67.3 ms | 75.6 ms |
| system CPU per run | 1.6 s | 4.0 to 4.2 s | 12.7 to 14.5 s | 41.9 to 43.5 s |
| involuntary context switches per run | 0.32 to 0.36 M | 1.07 to 1.12 M | 1.2 to 1.4 M | 6.1 to 6.5 M |
| peak RSS per run | 137 MB (max) | 85 MB (max) | 506, 492, 492 MB | 470, 527, 564 MB |

User CPU time was equal, but the port spent three times more system time, was preempted three to five times
more often and served 15 to 20 % fewer requests per second with 20 clients. The cause: the source body is
read 4 KiB at a time (`imgproxy_asyncbuffer::CHUNK_SIZE`, as in Go), and each read of a `tokio::fs::File`
is a round trip to the blocking thread pool, about 410 round trips per request for these sources. Go reads
the file with plain `read` calls. The fix is a 64 KiB `BufReader` around the file in
`crates/storage-fs/src/reader.rs`. It removed the whole difference (the tables above).

## First baseline of the Go original (24 Dec, machine under heavy load)

This run is from the time before the port existed, while other workloads kept the load average between 300 and 550.
It stays for the record. The comparison above replaces it.

### go-c20

- requests/s per run: 23.9, 20.2, 28.8
- failed checks: 4 of 9000
- peak RSS: 516 MB
- server CPU seconds per run (user+sys): 152.3, 161.0, 176.8
- load average (1 min) before each run: 403.59, 463.60, 554.08

| group | median ms | p95 ms | min ms | body KB |
|---|---:|---:|---:|---:|
| gif_anim | 291.1 | 1226.1 | 36.1 | 33.7 |
| jpg_complex | 1023.6 | 2482.4 | 62.2 | 38.1 |
| jpg_fill_smart | 276.7 | 1483.3 | 22 | 30.8 |
| jpg_fit | 806.4 | 1693.8 | 37.4 | 77.9 |
| jpg_small | 26.1 | 431 | 2.9 | 9.5 |
| jpg_to_avif | 592.7 | 1564.1 | 35.3 | 12.4 |
| jpg_to_webp | 2697.2 | 4483.4 | 158.5 | 84 |
| png | 1085.1 | 2374.5 | 110.2 | 240.4 |
| png_to_jpg_extend | 679.8 | 1665.1 | 48 | 52.7 |
| raw | 0.6 | 53.4 | 0.2 | 63.9 |
| svg_to_png | 87.6 | 686 | 11.6 | 7.3 |
| webp_blur_to_jpg | 309 | 2281.6 | 23.5 | 16.9 |

### go-c1

- requests/s per run: 16.3, 16.7, 17.4
- failed checks: 0 of 1200
- peak RSS: 142 MB
- server CPU seconds per run (user+sys): 32.7, 31.5, 31.0
- load average (1 min) before each run: 531.77, 382.39, 314.51

| group | median ms | p95 ms | min ms | body KB |
|---|---:|---:|---:|---:|
| gif_anim | 33.6 | 84.2 | 26.5 | 33.7 |
| jpg_complex | 73.8 | 126.9 | 51.5 | 38.1 |
| jpg_fill_smart | 19.7 | 52.2 | 16.5 | 30.8 |
| jpg_fit | 44.5 | 93.1 | 36 | 77.9 |
| jpg_small | 3.7 | 16.2 | 2.8 | 9.5 |
| jpg_to_avif | 39.3 | 86.8 | 32.4 | 12.4 |
| jpg_to_webp | 169.9 | 283.6 | 119.5 | 84 |
| png | 113.5 | 163.1 | 67.6 | 240.4 |
| png_to_jpg_extend | 42.3 | 95.2 | 32.8 | 52.7 |
| raw | 0.4 | 1.4 | 0.3 | 63.9 |
| svg_to_png | 12.3 | 48.4 | 10.7 | 7.3 |
| webp_blur_to_jpg | 24.7 | 72.4 | 19 | 16.9 |
