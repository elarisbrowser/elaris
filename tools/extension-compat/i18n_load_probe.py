"""Records whether Chromium loads an extension whose localisation files are broken, and the error when it does not, as
the reference for the Rust tests of `elaris-extensions`'s i18n module. Run: `i18n_load_probe.py CHROME_BINARY [VARIANT...]` (named variants only, to re-record some); prints
`{variant: "loaded: <name>" | "error: <message>"}`. Each variant is a small extension built here from `MANIFEST` and
its own files."""
import http.server, json, pathlib, re, subprocess, sys, tempfile, threading, time

result = {}
done = threading.Event()
EN = {"hello": {"message": "Hello"}, "extName": {"message": "Probe"}}
MANIFEST = {"manifest_version": 3, "name": "__MSG_extName__", "version": "1.0", "default_locale": "en",
            "background": {"service_worker": "worker.js"}}


def messages(locale, content):
    return {f"_locales/{locale}/messages.json": content if isinstance(content, str) else json.dumps(content)}


def variant(manifest=None, files=None, drop=()):
    m = {k: v for k, v in {**MANIFEST, **(manifest or {})}.items() if k not in drop}
    return {"manifest": m, "files": files if files is not None else messages("en", EN)}


VARIANTS = {
    "baseline": variant(),
    "no_default_locale_but_locales_dir": variant(drop=("default_locale",), manifest={"name": "plain"}),
    "default_locale_dir_absent": variant({"default_locale": "de"}),
    "default_locale_without_locales_dir": variant({"name": "plain"}, files={}),
    "default_locale_hyphenated": variant({"default_locale": "en-US"}, files=messages("en_US", EN)),
    "default_locale_not_a_locale": variant({"default_locale": "not a locale"}, files=messages("not a locale", EN)),
    "default_catalog_malformed": variant(files=messages("en", "{ not json")),
    # A top-level array catalog is not recorded: Chromium neither loads it nor logs a load error here, so there is no
    # result to compare against.
    "default_catalog_empty_object": variant({"name": "plain"}, files=messages("en", {})),
    "default_catalog_file_absent": variant(files={"_locales/en/other.txt": "x"}),
    "other_catalog_malformed": variant(files={**messages("en", EN), **messages("fr", "{ not json")}),
    "other_catalog_file_absent": variant(files={**messages("en", EN), "_locales/fr/other.txt": "x"}),
    "other_locale_dir_invalid_name": variant(files={**messages("en", EN), **messages("not a locale", EN)}),
    "other_locale_dir_hyphenated": variant(files={**messages("en", EN), **messages("en-US", EN)}),
    "manifest_message_undefined": variant({"name": "__MSG_nope__"}),
    "manifest_message_name_case": variant({"name": "__MSG_EXTNAME__"}),
    "manifest_message_predefined": variant({"name": "__MSG_@@extension_id__"}),
    "manifest_message_only_in_other_locale": variant({"name": "__MSG_frOnly__"},
        files={**messages("en", EN), **messages("fr", {"frOnly": {"message": "x"}})}),
    "manifest_message_inside_text": variant({"name": "a __MSG_hello__ b"}),
    "manifest_message_in_version": variant({"version": "__MSG_hello__"}),
    "message_without_message_field": variant(files=messages("en", {**EN, "bad": {}})),
    "message_not_a_string": variant(files=messages("en", {**EN, "bad": {"message": 5}})),
    "message_name_with_space": variant(files=messages("en", {**EN, "a b": {"message": "x"}})),
    "message_name_non_ascii": variant(files=messages("en", {**EN, "é": {"message": "x"}})),
    "message_names_differing_by_case": variant(files=messages("en", {**EN, "Hello": {"message": "y"}})),
    "undefined_placeholder": variant(files=messages("en", {**EN, "bad": {"message": "[$nothere$]"}})),
    "placeholder_without_content": variant(files=messages("en", {**EN, "bad": {"message": "$x$", "placeholders": {"x": {}}}})),
    "placeholders_differing_by_case": variant(files=messages("en", {**EN, "bad": {"message": "$a$",
        "placeholders": {"a": {"content": "1"}, "A": {"content": "2"}}}})),
    "placeholder_name_with_space": variant(files=messages("en", {**EN, "bad": {"message": "x",
        "placeholders": {"a b": {"content": "1"}}}})),
    "dollar_name_undefined_digits": variant(files=messages("en", {**EN, "bad": {"message": "$1$2"}})),
    "lone_dollars_fine": variant(files=messages("en", {**EN, "ok": {"message": "5$ and $x and $$ and $ "}})),
}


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

    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", "0")
        self.end_headers()


def run(chrome, name, spec, port):
    # Removed afterwards, even when the run raises, once Chromium has exited and no longer holds its profile.
    with tempfile.TemporaryDirectory() as directory:
        return run_in(pathlib.Path(directory), chrome, name, spec, port)


def run_in(work, chrome, name, spec, port):
    done.clear()
    extension = work / "ext"
    extension.mkdir()
    (extension / "manifest.json").write_text(json.dumps(spec["manifest"]))
    (extension / "worker.js").write_text(
        f"fetch('http://127.0.0.1:{port}/', {{ method: 'POST', body: JSON.stringify({{ name: chrome.runtime.getManifest().name, "
        f"hello: chrome.i18n.getMessage('hello') }}) }});")
    for path, content in spec["files"].items():
        (extension / path).parent.mkdir(parents=True, exist_ok=True)
        (extension / path).write_text(content)
    log = work / "chrome.log"
    with open(log, "w") as stderr:
        process = subprocess.Popen(
            [chrome, "--headless=new", f"--user-data-dir={work}/profile", f"--load-extension={extension}",
             "--disable-features=DisableLoadExtensionCommandLineSwitch", "--no-first-run", "--enable-logging=stderr", "--v=0",
             f"http://127.0.0.1:{port}/"], stdout=subprocess.DEVNULL, stderr=stderr)
        deadline = time.time() + 40
        loaded = False
        while time.time() < deadline and not loaded:
            loaded = done.wait(0.5)
            if not loaded and "Failed to load extension" in log.read_text(errors="replace"):
                break
        process.terminate()
        process.wait()
    if loaded:
        return f"loaded: {json.dumps(dict(result), sort_keys=True)}"
    for line in log.read_text(errors="replace").splitlines():
        if "Failed to load extension from:" in line:
            return "error: " + line.split("Failed to load extension from:", 1)[1].split(". ", 1)[1].strip()
    # Neither is a result: recording it would pass for a Chromium refusal.
    raise RuntimeError(f"{name}: Chromium neither loaded the extension nor reported an error; run it again")


def main():
    # The handler needs OPTIONS for the worker's cross-origin POST.
    def do_options(self):
        self.send_response(204)
        for key, value in (("Access-Control-Allow-Origin", "*"), ("Access-Control-Allow-Methods", "POST"), ("Access-Control-Allow-Headers", "*")):
            self.send_header(key, value)
        self.end_headers()
    Handler.do_OPTIONS = do_options
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    port = server.server_address[1]
    threading.Thread(target=server.serve_forever, daemon=True).start()
    only = sys.argv[2:]
    report = {name: run(sys.argv[1], name, spec, port) for name, spec in VARIANTS.items() if not only or name in only}
    # Messages name the temporary directory the extension was unpacked in.
    text = re.sub(r"/[^ ']*?/ext/", "<ext>/", json.dumps(report, indent=1, sort_keys=True))
    print(text)


main()
