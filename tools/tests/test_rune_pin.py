# SPDX-License-Identifier: GPL-3.0-only

import subprocess
import tempfile
import unittest
from pathlib import Path

from check_rune_pin import RUNE_URL, fetch_pin, rune_pin


class RunePinTests(unittest.TestCase):
    def setUp(self):
        self.sha = "a" * 40
        pin = {"git": RUNE_URL, "rev": self.sha}
        self.manifest = {
            "dependencies": {"rune": pin.copy(), "rune-kit": pin.copy()},
            "patch": {"crates-io": {"winit": pin.copy()}},
        }

    def test_consistent_full_sha(self):
        self.assertEqual(rune_pin(self.manifest), self.sha)

    def test_short_sha_is_rejected(self):
        self.manifest["dependencies"]["rune"]["rev"] = self.sha[:7]
        with self.assertRaisesRegex(ValueError, "full Git SHA"):
            rune_pin(self.manifest)

    def test_mixed_patch_revision_is_rejected(self):
        self.manifest["patch"]["crates-io"]["winit"]["rev"] = "b" * 40
        with self.assertRaisesRegex(ValueError, "winit"):
            rune_pin(self.manifest)

    def test_exact_fetch_accepts_published_commit_and_rejects_missing_commit(self):
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            subprocess.run(["git", "init", "--quiet", repo], check=True)
            subprocess.run(
                ["git", "-C", repo, "-c", "user.name=Test", "-c", "user.email=test@example.org",
                 "commit", "--quiet", "--allow-empty", "-m", "Publish a fixture commit"],
                check=True,
            )
            rev = subprocess.check_output(
                ["git", "-C", repo, "rev-parse", "HEAD"], text=True
            ).strip()
            fetch_pin(repo.as_uri(), rev)
            with self.assertRaises(subprocess.CalledProcessError):
                fetch_pin(repo.as_uri(), "0" * 39 + "1")
