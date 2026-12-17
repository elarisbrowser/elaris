"""Fetch a development runtime only from the canonical, successful main producer."""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import zipfile
import zlib
from pathlib import Path

from . import release_engine as native, ui

REPOSITORY = "obliqueco/elaris"
REPOSITORY_ID = 1393447642
MAX_DOWNLOAD = 1024**3
MAX_INSTALLED = 3 * MAX_DOWNLOAD
ERRORS = (zipfile.BadZipFile, zlib.error, EOFError, NotImplementedError)


def _api(endpoint: str, *, output=None) -> dict | None:
    # Use the caller's existing GitHub CLI login, not repository remotes or custom hosts.
    result = subprocess.run(
        ["gh", "api", "--hostname", "github.com", f"repos/{REPOSITORY}/actions/{endpoint}"],
        env={**os.environ, "GH_PROMPT_DISABLED": "1"}, stdin=subprocess.DEVNULL,
        stdout=output or subprocess.PIPE, stderr=subprocess.PIPE, timeout=600 if output else 15, check=True,
    )
    return None if output else json.loads(result.stdout)


def _successful(run: dict, target: str) -> bool:
    """A failure on another architecture must not disqualify this target's successful job."""
    if run["status"] != "completed":
        return False
    if run["conclusion"] == "success":
        return True
    if run["conclusion"] != "failure":
        return False
    jobs = _api(f"runs/{int(run['id'])}/attempts/{int(run['run_attempt'])}/jobs")["jobs"]
    expected = f"Ladybird ({target})"
    return any(job["name"].split(" / ")[-1] == expected and job["head_sha"] == run["head_sha"]
               and job["run_id"] == run["id"] and job["status"] == "completed"
               and job["conclusion"] == "success" for job in jobs)


def _select(identity: str, workflow: str, target: str) -> tuple[dict, dict]:
    for artifact in _api(f"artifacts?name={identity}&per_page=10")["artifacts"]:
        source = artifact["workflow_run"]
        if (artifact["name"] != identity or artifact["expired"] or source["head_branch"] != "main"
                or source["repository_id"] != REPOSITORY_ID or source["head_repository_id"] != REPOSITORY_ID
                or not 0 < artifact["size_in_bytes"] <= MAX_DOWNLOAD
                or not re.fullmatch(r"sha256:[0-9a-f]{64}", artifact["digest"])):
            continue
        run = _api(f"runs/{int(source['id'])}")
        if (run["id"] == source["id"] and run["head_sha"] == source["head_sha"]
                and run["repository"]["id"] == run["head_repository"]["id"] == REPOSITORY_ID
                and run["head_branch"] == "main" and run["path"] in (workflow, f"{workflow}@main", f"{workflow}@refs/heads/main")
                and run["event"] in ("push", "workflow_dispatch")
                and _successful(run, target)):
            return artifact, run
    raise ValueError("no completed main build")


def _member(name: str) -> Path:
    path = Path(name)
    if (not path.parts or path.is_absolute() or ".." in path.parts or path.as_posix() != name
            or "\\" in name or "\0" in name or name == native.MANIFEST):
        raise ValueError("invalid developer runtime path")
    return path


def _install(archive: zipfile.ZipFile, files: dict, contents: Path, reserved: frozenset[str]) -> None:
    if len(files) > 50000 or reserved.intersection(files):
        raise ValueError("unexpected runtime inventory")
    contents.mkdir(parents=True, exist_ok=True)
    links = []
    total = 0
    for name, entry in sorted(files.items()):
        path = contents / _member(name)
        kind, mode = entry[:2]
        if kind == "symlink":
            # Never write through links. Only relative, in-tree targets are portable.
            _member(mode)
            links.append((path, mode))
            continue
        if type(mode) is not int or mode & ~0o777:
            raise ValueError("invalid developer runtime permissions")
        if kind == "directory":
            path.mkdir()
        elif kind == "file" and re.fullmatch("[0-9a-f]{64}", entry[2]):
            info = archive.getinfo(f"blobs/{entry[2]}")
            total += info.file_size
            if total > MAX_INSTALLED:
                raise ValueError("developer runtime too large")
            with archive.open(info) as source, path.open("xb") as dest:
                shutil.copyfileobj(source, dest)
        else:
            raise ValueError("invalid developer runtime entry")
        path.chmod(mode)
    for path, link in links:
        path.symlink_to(link)


def fetch(identity: str, workflow: str, target: str, staging: Path, contents: Path,
          reserved: frozenset[str]) -> None:
    artifact, run = _select(identity, workflow, target)
    ui.info("Downloading Ladybird build from obliqueco/elaris…")
    path = staging.parent / "runtime.zip"
    with path.open("xb") as stream:
        _api(f"artifacts/{int(artifact['id'])}/zip", output=stream)
    if path.stat().st_size != artifact["size_in_bytes"] or f"sha256:{native._hash(path)}" != artifact["digest"]:
        raise ValueError("GitHub artifact digest mismatch")
    with zipfile.ZipFile(path) as archive:
        if archive.getinfo(native.MANIFEST).file_size > 16 * 1024**2:
            raise ValueError("runtime manifest too large")
        raw = archive.read(native.MANIFEST)
        manifest = json.loads(raw)
        if (manifest["identity"] != identity or manifest["producer"] != run["head_sha"]
                or manifest["run"] != str(run["id"]) or manifest["attempt"] != str(run["run_attempt"])):
            raise ValueError("runtime provenance mismatch")
        _install(archive, manifest["files"], contents, reserved)
        (staging / native.MANIFEST).write_bytes(raw)
