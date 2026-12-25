#!/usr/bin/env python3
"""Run compare.sh with the same groups and weights over a shared HTTP origin.

Usage after sourcing env.sh, with fresh labels as for compare.sh:
BENCH_GROUPS=raw python3 bench/compare-http.py BIN_A LABEL_A BIN_B LABEL_B 3
"""

import functools
import http.server
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading

BENCH = Path(__file__).resolve().parent


class Origin(http.server.SimpleHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    disable_nagle_algorithm = True

    def log_message(self, *args):
        pass


def main():
    handler = functools.partial(Origin, directory=BENCH / "images")
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        prefix = f"http://127.0.0.1:{server.server_port}/"
        # run.sh sets URLS_PATH explicitly. Rewrite the source scheme in the
        # k6 init phase, keeping the upstream iteration and metrics unchanged.
        script = Path(os.getenv("K6_SCRIPT", BENCH / "../../imgproxy/k6/index.js"))
        source = script.read_text()
        if source.count("open(urls_path)") != 1:
            sys.exit("Cannot identify the URL loader in the k6 script")
        source = source.replace(
            "open(urls_path)", f"open(urls_path).replaceAll('local:///', '{prefix}')"
        )
        with tempfile.NamedTemporaryFile(mode="w", suffix=".js", dir=os.environ["TMPDIR"]) as js:
            js.write(source)
            js.flush()
            env = dict(os.environ, K6_SCRIPT=js.name, IMGPROXY_ALLOW_LOOPBACK_SOURCE_ADDRESSES="true")
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                return subprocess.call([BENCH / "compare.sh", *sys.argv[1:]], env=env)
            finally:
                server.shutdown()


if __name__ == "__main__":
    sys.exit(main())
