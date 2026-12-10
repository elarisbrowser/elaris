"""Tests for the developer CLI argument parser."""

import io
import sys
import tempfile
import threading
import time
import unittest
from contextlib import redirect_stdout
from pathlib import Path

from cli import parser
from elaris_cli.project import _run_with_live_log


class RunVerboseTests(unittest.TestCase):
    def test_verbose_after_run_is_enabled(self) -> None:
        args = parser().parse_args(["run", "--verbose"])
        self.assertTrue(args.verbose)

    def test_global_verbose_is_preserved(self) -> None:
        args = parser().parse_args(["--verbose", "run"])
        self.assertTrue(args.verbose)

    def test_verbose_after_run_preserves_url(self) -> None:
        args = parser().parse_args(["run", "--verbose", "example.com"])
        self.assertTrue(args.verbose)
        self.assertEqual(args.url, "example.com")

    def test_live_log_streams_all_lines(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            log_path = Path(directory) / "elaris-run.log"
            script = (
                "import sys, time\n"
                "from pathlib import Path\n"
                "path = Path(sys.argv[1])\n"
                "path.write_text('first\\n')\n"
                "time.sleep(0.1)\n"
                "with path.open('a') as log:\n"
                "    log.write('second\\n')\n"
            )
            output = io.StringIO()
            with redirect_stdout(output):
                _run_with_live_log(sys.executable, "-c", script, str(log_path), log_path=log_path)

        self.assertEqual(output.getvalue(), "first\nsecond\n")

    def test_direct_child_output_is_streamed_before_the_child_exits(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            log_path = root / "elaris-run.log"
            release = root / "release"
            script = (
                "import sys, time\n"
                "from pathlib import Path\n"
                "print('ready', flush=True)\n"
                "release = Path(sys.argv[1])\n"
                "while not release.exists(): time.sleep(0.01)\n"
                "print('finished', flush=True)\n"
            )
            output = io.StringIO()
            result: list[int] = []
            with redirect_stdout(output):
                worker = threading.Thread(
                    target=lambda: result.append(
                        _run_with_live_log(
                            sys.executable,
                            "-c",
                            script,
                            str(release),
                            log_path=log_path,
                            capture_child_output=True,
                        )
                    )
                )
                worker.start()
                deadline = time.monotonic() + 3
                while "ready\n" not in output.getvalue() and time.monotonic() < deadline:
                    time.sleep(0.01)
                observed_while_running = output.getvalue()
                still_running = worker.is_alive()
                release.touch()
                worker.join(timeout=3)
            log_contents = log_path.read_text(encoding="utf-8")

        self.assertFalse(worker.is_alive())
        self.assertEqual(observed_while_running, "ready\n")
        self.assertTrue(still_running)
        self.assertEqual(result, [0])
        self.assertEqual(output.getvalue(), "ready\nfinished\n")
        self.assertEqual(log_contents, "ready\nfinished\n")
