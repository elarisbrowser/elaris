"""Records what Chromium does with `web_accessible_resources[].use_dynamic_url`, as the reference for
docs/extensions/dynamic-url.md and the tests that compare Elaris with it.
Run: `dynamic_url_probe.py CHROME_BINARY`; prints one JSON report. The extension is in `dynamic-url-probe/`.

The report holds what the worker saw, what a content script saw and which URLs a web page could load, what an extension
page opened by its real ID reported, and where a tab opened by the dynamic host ended up.

Not observed: whether the dynamic host changes on reload and restart (headless Chrome did not complete a
`chrome.runtime.reload()` here), and what a page opened by the dynamic host reports (its tab shows the real ID, but
its script reported nothing). docs/extensions/dynamic-url.md lists both as unverified."""
import http.server, json, pathlib, shutil, subprocess, sys, tempfile, threading, time

result = {}
lock = threading.Lock()
changed = threading.Event()
WANTED = {"worker1", "content", "page:viaRealId", "tab:viaDynamicHost"}
PAGE = b"<!doctype html><p>test page</p>"


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        with lock:
            result.update(json.loads(body))
        changed.set()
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
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(PAGE)))
        self.end_headers()
        self.wfile.write(PAGE)


def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = server.server_address[1]
    threading.Thread(target=server.serve_forever, daemon=True).start()
    work = pathlib.Path(tempfile.mkdtemp())
    extension = work / "ext"
    shutil.copytree(pathlib.Path(__file__).parent / "dynamic-url-probe", extension)
    for path in extension.iterdir():
        path.write_text(path.read_text().replace("__PORT__", str(port)))
    process = subprocess.Popen(
        [sys.argv[1], "--headless=new", f"--user-data-dir={work}/profile", f"--load-extension={extension}",
         "--disable-features=DisableLoadExtensionCommandLineSwitch", "--no-first-run", f"http://127.0.0.1:{port}/"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    deadline = time.time() + 90
    while time.time() < deadline and not WANTED <= result.keys():
        changed.wait(2)
        changed.clear()
    process.terminate()
    missing = sorted(WANTED - result.keys())
    if missing:
        print(json.dumps(result, indent=1, sort_keys=True), file=sys.stderr)
        sys.exit(f"the probe did not finish; missing {missing}")
    # The real ID comes from the unpacked path and the dynamic host is random, so both are replaced by names.
    text = json.dumps(result, indent=1, sort_keys=True)
    text = text.replace(result["dynamicHost"], "<dynamic>").replace(result["worker1"]["id"], "<id>")
    print(text)


main()
