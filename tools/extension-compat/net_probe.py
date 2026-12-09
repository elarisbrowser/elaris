"""Records what Chromium does with cookies and headers on an extension's requests to a local server, for comparison
with the Elaris engine tests. Run: `net_probe.py CHROME_BINARY`. The worker is in `net-probe/`."""
import http.server, json, pathlib, subprocess, sys, tempfile, threading, urllib.parse

reports, log, done = {}, [], threading.Event()


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, body="", headers=(), status=200):
        self.send_response(status)
        for name, value in headers:
            # A value taken from the request must not be able to end the header.
            self.send_header(name, value.replace("\r", "").replace("\n", ""))
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body.encode())

    def do_GET(self):
        url = urllib.parse.urlparse(self.path)
        query = urllib.parse.parse_qs(url.query)
        host = self.headers.get("Host", "").split(":")[0]
        log.append({"host": host, "path": url.path, "cookie": self.headers.get("Cookie"), "origin": self.headers.get("Origin")})
        cors = [("Access-Control-Allow-Origin", self.headers.get("Origin") or "*"), ("Access-Control-Allow-Credentials", "true")]
        if url.path == "/report":
            key, value = next(iter(query.items()))
            reports[key] = value[0]
            if key == "done":
                done.set()
            return self.send("ok", cors)
        if url.path == "/set":
            return self.send("set", [("Set-Cookie", f"{query['name'][0]}=1; Path=/")])
        if url.path == "/set-cors":
            return self.send("set", [("Set-Cookie", f"{query['name'][0]}=1; Path=/")] + cors)
        if url.path in ("/cookie", "/cookie-cors"):
            return self.send(self.headers.get("Cookie") or "none", cors if url.path.endswith("cors") else [])
        if url.path == "/origin":
            return self.send(self.headers.get("Origin") or "none")
        self.send("hi")


def main():
    chrome = sys.argv[1]
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = server.server_address[1]
    threading.Thread(target=server.serve_forever, daemon=True).start()
    work = pathlib.Path(tempfile.mkdtemp())
    ext = work / "ext"
    ext.mkdir()
    probe = pathlib.Path(__file__).parent / "net-probe"
    (ext / "manifest.json").write_text((probe / "manifest.json").read_text())
    (ext / "worker.js").write_text((probe / "worker.js").read_text().replace("__PORT__", str(port)))
    process = subprocess.Popen(
        [chrome, "--headless=new", f"--user-data-dir={work}/profile", f"--load-extension={ext}",
         "--disable-features=DisableLoadExtensionCommandLineSwitch", "--no-first-run", f"http://127.0.0.1:{port}/page"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    finished = done.wait(60)
    process.terminate()
    process.wait()
    print(json.dumps({"complete": finished, "reports": reports, "server": log}, indent=1))
    if not finished:
        sys.exit("the probe's worker did not finish: the output above is incomplete")


main()
