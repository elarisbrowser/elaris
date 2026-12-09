#!/usr/bin/env python3
"""Collects what the runtime-demo extension reports, for comparing Chromium with Elaris.

Serves the page the extension's content script runs on (/test) and records every /report request as one JSON line:
{"who": ..., "key": ..., "value": ...}. Used by run_chromium.py. For Elaris, run the Rust example with
ELARIS_RUNTIME_REPORTS=FILE set, which writes its reports in the same compact shape. Each run has values of its own
(the collector's port in URLs, `Date.now()` in `worker-start`), so pass both files through normalize.py, then diff.
"""

import json
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

PAGE = b"""<!doctype html><meta charset=utf-8><title>probe page</title>
<script>window.pageSecret = 'the page keeps this to itself';</script><body>probe</body>"""


def make_handler(output):
    lock = threading.Lock()

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            url = urlparse(self.path)
            if url.path == "/report":
                query = parse_qs(url.query)
                line = json.dumps(
                    {
                        "who": query["who"][0],
                        "key": query["key"][0],
                        "value": json.loads(query["value"][0]),
                    },
                    sort_keys=True,
                    separators=(",", ":"),
                )
                with lock:
                    output.write(line + "\n")
                    output.flush()
                self.send_response(204)
                self.send_header("Access-Control-Allow-Origin", "*")
                self.end_headers()
                return
            body = PAGE if url.path in ("/test", "/") else b""
            self.send_response(200 if body else 404)
            self.send_header("Content-Type", "text/html")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    return Handler


def bind(port, output):
    """Binds the collector, so a port that is taken fails the caller instead of a thread."""
    return ThreadingHTTPServer(("127.0.0.1", port), make_handler(output))


def serve(server, seconds):
    threading.Thread(target=server.serve_forever, daemon=True).start()
    time.sleep(seconds)
    server.shutdown()


if __name__ == "__main__":
    serve(bind(int(sys.argv[1]), sys.stdout), float(sys.argv[2]))
