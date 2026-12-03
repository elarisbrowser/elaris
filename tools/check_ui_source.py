# SPDX-License-Identifier: GPL-3.0-only

"""Check that the UI framework builds from this repository and not from an external checkout.

Elaris UI lives in `crates/`. Nothing in `Cargo.lock` may resolve from a Git source of the standalone Rune fork,
and every Elaris UI crate carries the same `clippy.toml` (clippy reads the one beside each crate's manifest).
"""

import re
import sys
import tomllib
from pathlib import Path

FORK = re.compile(r"git\+https?://github\.com/(?:elarisbrowser|anomalyco)/rune(?:\.git)?[?#]", re.IGNORECASE)


def external_ui_sources(lock: dict) -> list[str]:
    """Names and sources of locked packages that come from a standalone Rune repository."""
    return [
        f"{package['name']} ({package['source']})"
        for package in lock.get("package", [])
        if FORK.match(package.get("source") or "")
    ]


def stale_clippy_configs(crates: Path) -> list[str]:
    """Elaris UI crates whose clippy.toml is missing or differs from the one in `elaris-ui`."""
    reference = (crates / "elaris-ui" / "clippy.toml").read_text()
    stale = []
    for directory in sorted(crates.glob("elaris-ui*")):
        config = directory / "clippy.toml"
        if (directory / "Cargo.toml").exists() and (not config.is_file() or config.read_text() != reference):
            stale.append(directory.name)
    return stale


def main() -> int:
    try:
        with Path("Cargo.lock").open("rb") as lock:
            offenders = external_ui_sources(tomllib.load(lock))
    except (OSError, tomllib.TOMLDecodeError) as error:
        print(error, file=sys.stderr)
        return 1
    stale = stale_clippy_configs(Path("crates"))
    if stale:
        print("These Elaris UI crates need crates/elaris-ui/clippy.toml copied in:", ", ".join(stale), file=sys.stderr)
        return 1
    if offenders:
        print("The UI framework must come from this repository, but these packages use the Rune fork:", file=sys.stderr)
        print("\n".join(f"  {entry}" for entry in offenders), file=sys.stderr)
        return 1
    print("No package resolves from an external Rune repository.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
