"""Records what Chromium's `chrome.i18n` returns for the extension in `i18n-probe/`, once for each UI language given,
as the reference for docs/extensions/i18n.md and the Rust tests that compare Elaris with it.
Run: `i18n_probe.py CHROME_BINARY [LANG ...]`; prints a JSON object keyed by language. `--lang` is honoured on Linux and
Windows only: on macOS the UI language is the system's, so name that one (the committed baseline is `en-GB`, the language of the
machine it was recorded on) and expect every key to report it regardless.
The extension's ID, which depends on where it was unpacked, is replaced by `<id>`."""
import http.server, json, pathlib, shutil, subprocess, sys, tempfile, threading, time

result = {}
done = threading.Event()


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        result.clear()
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
        self.send_header("Content-Length", "0")
        self.end_headers()


def run(chrome, language, server, port):
    done.clear()
    work = pathlib.Path(tempfile.mkdtemp())
    extension = work / "ext"
    shutil.copytree(pathlib.Path(__file__).parent / "i18n-probe", extension)
    worker = extension / "worker.js"
    worker.write_text(worker.read_text().replace("__PORT__", str(port)))
    finished, error = launch(chrome, extension, work, language, port)
    if not finished or "crashed" in result:
        sys.exit(f"the probe did not finish for {language}: {result.get('crashed') or error or 'timed out'}")
    return dict(result["results"])


def launch(chrome, extension, work, language, port, timeout=60):
    """Runs Chromium with the extension until the worker reports or `timeout` passes. Returns whether it reported and
    the extension load error Chromium logged, if any."""
    log = work / "chrome.log"
    with open(log, "w") as stderr:
        process = subprocess.Popen(
            [chrome, "--headless=new", f"--user-data-dir={work}/profile", f"--load-extension={extension}", f"--lang={language}",
             "--disable-features=DisableLoadExtensionCommandLineSwitch", "--no-first-run", "--enable-logging=stderr", "--v=0",
             f"http://127.0.0.1:{port}/"],
            stdout=subprocess.DEVNULL, stderr=stderr)
        deadline = time.time() + timeout
        finished = False
        while time.time() < deadline and not finished:
            finished = done.wait(0.5)
            if not finished and "Failed to load extension" in log.read_text(errors="replace"):
                break
        process.terminate()
    error = next((line.split("Failed to load extension from:", 1)[1].split(". ", 1)[1].strip()
                  for line in log.read_text(errors="replace").splitlines() if "Failed to load extension from:" in line), None)
    return finished, error


def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = server.server_address[1]
    threading.Thread(target=server.serve_forever, daemon=True).start()
    languages = sys.argv[2:] or ["en-GB"]
    report = {language: run(sys.argv[1], language, server, port) for language in languages}
    text = json.dumps(report, indent=1, sort_keys=True)
    # The extension ID comes from the unpacked path; every run has its own.
    ids = {report_value["get:@@extension_id"]["value"] for report_value in report.values() if "value" in report_value.get("get:@@extension_id", {})}
    for extension_id in ids:
        text = text.replace(extension_id, "<id>")
    print(text)


main()
