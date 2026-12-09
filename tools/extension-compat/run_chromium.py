#!/usr/bin/env python3
"""Runs the runtime-demo extension in Chromium and prints what its contexts reported, one sorted JSON line each.

    run_chromium.py CHROME_BINARY EXTENSION_DIR [SECONDS]

The extension is copied, its report URL pointed at a local collector, and loaded into a fresh profile. The service
worker opens the extension page itself; the content script runs on the collector's /test page.
"""

import json
import pathlib
import shutil
import subprocess
import sys
import tempfile
import threading

sys.path.insert(0, str(pathlib.Path(__file__).parent))
import collector  # noqa: E402

PORT = 18765


def main():
    chrome, source = sys.argv[1], pathlib.Path(sys.argv[2])
    seconds = float(sys.argv[3]) if len(sys.argv) > 3 else 25
    with tempfile.TemporaryDirectory() as scratch:
        scratch = pathlib.Path(scratch)
        extension = scratch / "extension"
        shutil.copytree(source, extension)
        (extension / "config.js").write_text(
            f"globalThis.PROBE_REPORT_URL = 'http://127.0.0.1:{PORT}/report';\n"
        )
        lines = scratch / "reports.jsonl"
        with lines.open("w") as output:
            server = collector.bind(PORT, output)
            thread = threading.Thread(target=collector.serve, args=(server, seconds), daemon=True)
            thread.start()
            browser = subprocess.Popen(
                [
                    chrome,
                    "--headless=new",
                    f"--user-data-dir={scratch / 'profile'}",
                    f"--load-extension={extension}",
                    "--disable-features=DisableLoadExtensionCommandLineSwitch",
                    "--no-first-run",
                    f"http://127.0.0.1:{PORT}/test",
                ],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            thread.join()
            browser.terminate()
            try:
                browser.wait(10)
            except subprocess.TimeoutExpired:
                browser.kill()
        for line in sorted(lines.read_text().splitlines()):
            print(line)


if __name__ == "__main__":
    main()
