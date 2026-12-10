"""Records what Chromium does with `chrome.storage`, for comparison with the Elaris engine tests and as the reference
for docs/extensions/storage-api.md. Run: `storage_probe.py CHROME_BINARY`; prints the worker's JSON report.
The extension is in `storage-probe/`."""
import http.server, json, pathlib, subprocess, sys, tempfile, threading

result = {}
done = threading.Event()


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        result.update(json.loads(body))
        done.set()
        self.send_response(200)
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Content-Length", "0")
        self.end_headers()

    def do_OPTIONS(self):
        self.send_response(204)
        for name, value in (("Access-Control-Allow-Origin", "*"), ("Access-Control-Allow-Methods", "POST"), ("Access-Control-Allow-Headers", "*")):
            self.send_header(name, value)
        self.end_headers()

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", "2")
        self.end_headers()
        self.wfile.write(b"hi")


def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = server.server_address[1]
    threading.Thread(target=server.serve_forever, daemon=True).start()
    work = pathlib.Path(tempfile.mkdtemp())
    extension = work / "ext"
    extension.mkdir()
    probe = pathlib.Path(__file__).parent / "storage-probe"
    (extension / "manifest.json").write_text((probe / "manifest.json").read_text())
    (extension / "worker.js").write_text((probe / "worker.js").read_text().replace("__PORT__", str(port)))
    process = subprocess.Popen(
        [sys.argv[1], "--headless=new", f"--user-data-dir={work}/profile", f"--load-extension={extension}",
         "--disable-features=DisableLoadExtensionCommandLineSwitch", "--no-first-run", f"http://127.0.0.1:{port}/"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    finished = done.wait(120)
    process.terminate()
    if not finished or result.get("done") != 1 or "crashed" in result:
        sys.exit(f"the probe did not finish: {result.get('crashed', 'timed out')}")
    print(json.dumps(result, indent=1, sort_keys=True))


main()
