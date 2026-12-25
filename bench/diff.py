#!/usr/bin/env python3
"""Differential test: sends every request of a list to two imgproxy binaries
and compares status, headers and body.

usage: diff.py <reference-binary> <candidate-binary> <requests-file> [out-dir]

Requests file: one request per line, `PATH` optionally followed by
tab-separated `Header: value` pairs. Blank lines and `#` comments are skipped.
`{http}` in a path stands for a static file server that this script runs over
the images directory, for requests with an HTTP source.

Both servers get the caller's environment plus their own IMGPROXY_BIND on
127.0.0.1, and are stopped when the script ends. With IMGPROXY_KEY and
IMGPROXY_SALT in the environment, the `/unsafe` prefix of every path is
replaced by a valid signature. Bodies that differ are saved to the out dir
and compared pixel by pixel with the vips CLI.
"""

import base64
import functools
import hashlib
import hmac
import http.server
import threading

import http.client
import os
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

PORTS = {"ref": 18083, "cand": 18084}
SOURCE_PORT = 18085
VOLATILE_HEADERS = {"date", "expires", "server-timing", "x-request-id"}
REQUEST_TIMEOUT = 60
START_TIMEOUT = 15


def start(name, binary, out_dir):
    env = dict(os.environ, IMGPROXY_BIND=f"127.0.0.1:{PORTS[name]}")
    log = open(out_dir / f"{name}.server.log", "wb")
    proc = subprocess.Popen([binary], env=env, stdout=log, stderr=subprocess.STDOUT)
    deadline = time.monotonic() + START_TIMEOUT
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            sys.exit(f"{name} server exited with {proc.returncode}, see {log.name}")
        try:
            socket.create_connection(("127.0.0.1", PORTS[name]), timeout=0.2).close()
            return proc
        except OSError:
            time.sleep(0.1)
    proc.kill()
    sys.exit(f"{name} server did not open its port in {START_TIMEOUT} s")


def start_source(directory):
    """Serves `directory` on 127.0.0.1 from a daemon thread."""
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=directory)
    handler.log_message = lambda *args: None
    server = http.server.ThreadingHTTPServer(("127.0.0.1", SOURCE_PORT), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()


def sign(path, key, salt):
    """Replaces the `/unsafe` prefix of `path` with its imgproxy signature."""
    if not path.startswith("/unsafe/"):
        return path
    signed = path[len("/unsafe"):]
    digest = hmac.new(key, salt + signed.encode(), hashlib.sha256).digest()
    return "/" + base64.urlsafe_b64encode(digest).decode().rstrip("=") + signed


def fetch(name, path, headers):
    conn = http.client.HTTPConnection("127.0.0.1", PORTS[name], timeout=REQUEST_TIMEOUT)
    try:
        conn.request("GET", path, headers=headers)
        resp = conn.getresponse()
        body = resp.read()
        kept = {k.lower(): v for k, v in resp.getheaders() if k.lower() not in VOLATILE_HEADERS}
        return resp.status, kept, body
    except OSError as err:
        return 0, {"error": str(err)}, b""
    finally:
        conn.close()


def vips(*args):
    return subprocess.run(["vips", *args], capture_output=True, text=True, timeout=120)


def pixel_diff(a, b, tmp):
    """Returns the largest absolute pixel difference, or a reason string."""
    load = "[n=-1]" if a.suffix in (".gif", ".webp") else ""
    sub, absd = tmp / "sub.v", tmp / "abs.v"
    for step in (
        ("subtract", f"{a}{load}", f"{b}{load}", str(sub)),
        ("abs", str(sub), str(absd)),
    ):
        res = vips(*step)
        if res.returncode != 0:
            return res.stderr.strip().splitlines()[-1] if res.stderr.strip() else "vips failed"
    res = vips("max", str(absd))
    return float(res.stdout.strip()) if res.returncode == 0 else "vips max failed"


def main():
    if len(sys.argv) < 4:
        sys.exit(__doc__)
    ref_bin, cand_bin, requests_file = sys.argv[1:4]
    out_dir = Path(sys.argv[4] if len(sys.argv) > 4 else "diff-out")
    out_dir.mkdir(parents=True, exist_ok=True)

    key = bytes.fromhex(os.environ.get("IMGPROXY_KEY", ""))
    salt = bytes.fromhex(os.environ.get("IMGPROXY_SALT", ""))

    requests = []
    for line in Path(requests_file).read_text().splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        path, *header_lines = line.split("\t")
        headers = dict(h.split(": ", 1) for h in header_lines)
        path = path.strip().replace("{http}", f"http://127.0.0.1:{SOURCE_PORT}")
        requests.append((sign(path, key, salt) if key and salt else path, headers))

    start_source(os.environ["IMGPROXY_LOCAL_FILESYSTEM_ROOT"])

    procs = [start("ref", ref_bin, out_dir), start("cand", cand_bin, out_dir)]
    counts = {"same": 0, "pixel-identical": 0, "mismatch": 0}
    statuses = {}
    try:
        for i, (path, headers) in enumerate(requests, 1):
            ref = fetch("ref", path, headers)
            cand = fetch("cand", path, headers)
            problems = []
            statuses[ref[0]] = statuses.get(ref[0], 0) + 1
            if os.environ.get("DIFF_VERBOSE"):
                print(f"{i:03d} {ref[0]} {ref[1].get('content-type', '-')} {len(ref[2])} {path}")

            if ref[0] != cand[0]:
                problems.append(f"status {ref[0]} != {cand[0]}")
            for key in sorted(set(ref[1]) | set(cand[1])):
                if key == "content-length":
                    continue
                if ref[1].get(key) != cand[1].get(key):
                    problems.append(f"header {key}: {ref[1].get(key)!r} != {cand[1].get(key)!r}")

            verdict = "same"
            if ref[2] != cand[2]:
                ext = "." + ref[1].get("content-type", "bin").split("/")[-1].split("+")[0].split(";")[0]
                a, b = out_dir / f"{i:03d}.ref{ext}", out_dir / f"{i:03d}.cand{ext}"
                a.write_bytes(ref[2])
                b.write_bytes(cand[2])
                is_raster = ref[1].get("content-type", "").startswith("image/") and ext != ".svg"
                diff = pixel_diff(a, b, out_dir) if is_raster and ref[0] == cand[0] == 200 else "bodies differ"
                if diff == 0:
                    verdict = "pixel-identical"
                else:
                    problems.append(f"body: {len(ref[2])} vs {len(cand[2])} bytes, pixel diff {diff}")

            if problems:
                verdict = "mismatch"
                print(f"MISMATCH {i:03d} {path} {headers or ''}")
                for p in problems:
                    print(f"    {p}")
            counts[verdict] += 1
    finally:
        for proc in procs:
            proc.send_signal(signal.SIGINT)
        for proc in procs:
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()

    print(f"{len(requests)} requests: " + ", ".join(f"{v} {k}" for k, v in counts.items()))
    print("reference statuses: " + ", ".join(f"{k}: {v}" for k, v in sorted(statuses.items())))
    sys.exit(1 if counts["mismatch"] else 0)


if __name__ == "__main__":
    main()
