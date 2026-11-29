# SPDX-License-Identifier: GPL-3.0-only

"""Check that the Rune revision pinned by Elaris can be fetched without a local cache."""

import re
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

RUNE_URL = "https://github.com/elarisbrowser/rune"


def rune_pin(manifest):
    dependencies = manifest.get("dependencies", {})
    patches = manifest.get("patch", {}).get("crates-io", {})
    rune = dependencies.get("rune", {})
    rev = rune.get("rev") if isinstance(rune, dict) else None
    if (
        not isinstance(rev, str)
        or not re.fullmatch(r"[0-9a-f]{40}", rev)
        or rune.get("git") != RUNE_URL
    ):
        raise ValueError("Cargo.toml must pin Rune from the Elaris fork to a full Git SHA.")
    entries = {"rune-kit": dependencies.get("rune-kit", {}), **patches}
    for name, entry in entries.items():
        if name != "rune-kit" and (
            not isinstance(entry, dict) or entry.get("git") != RUNE_URL
        ):
            continue
        if not isinstance(entry, dict) or entry.get("git") != RUNE_URL or entry.get("rev") != rev:
            raise ValueError(f"Cargo.toml entry {name} must use the same Rune fork and SHA.")
    return rev


def fetch_pin(url, rev):
    with tempfile.TemporaryDirectory() as directory:
        subprocess.run(["git", "init", "--quiet", "--bare", directory], check=True)
        subprocess.run(
            ["git", "-C", directory, "fetch", "--quiet", "--no-tags", "--depth=1", url, rev],
            check=True,
            capture_output=True,
            text=True,
            timeout=90,
        )
        fetched = subprocess.check_output(
            ["git", "-C", directory, "rev-parse", "FETCH_HEAD^{commit}"], text=True
        ).strip()
        if fetched != rev:
            raise ValueError(f"Expected Rune at {rev}, but Git fetched {fetched}.")


def main():
    try:
        with Path("Cargo.toml").open("rb") as manifest:
            rev = rune_pin(tomllib.load(manifest))
    except (OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 1
    try:
        fetch_pin(RUNE_URL, rev)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        detail = getattr(error, "stderr", None) or str(error)
        print(f"Could not fetch Rune commit {rev}: {detail.strip()}", file=sys.stderr)
        print(
            "Push the pinned commit to the Elaris Rune fork, or retry if GitHub is unavailable.",
            file=sys.stderr,
        )
        return 1
    print(f"Rune commit {rev} is fetchable.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
