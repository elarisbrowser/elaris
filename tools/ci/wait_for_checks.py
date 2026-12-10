# SPDX-License-Identifier: GPL-3.0-only

"""Wait until every check a pull request is expected to have has registered and passed, for one exact commit.

A commit is not green because the checks seen so far passed. Workflows with a `paths:` filter, and external checks
such as CodeQL, register minutes after the cheap ones, so "all visible checks passed" is true early and means
nothing. This derives the expected set from `.github/workflows` and the files the pull request changes, then
refuses to report success until each expected workflow has a run on the exact head commit and every check on that
commit has finished successfully.

    python3 tools/ci/wait_for_checks.py <pr-number> [--timeout SECONDS] [--interval SECONDS]

Exit status: 0 green, 1 a check failed, 2 timed out, 3 head moved while waiting.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import time
from dataclasses import dataclass
from pathlib import Path

WORKFLOWS = Path(__file__).resolve().parents[2] / ".github" / "workflows"

# Checks that are not workflow jobs but must be present. CodeQL's default setup runs outside `.github/workflows`.
EXTERNAL_CHECKS = ("Analyze (actions)", "Analyze (c-cpp)", "Analyze (python)", "Analyze (rust)")

GOOD = {"success", "neutral", "skipped"}
# What a finished check that is not green looks like.
BAD = {"failure", "cancelled", "timed_out", "action_required", "startup_failure", "stale"}


@dataclass(frozen=True)
class Workflow:
    name: str
    # `None` means every pull request triggers it.
    paths: tuple[str, ...] | None
    triggered_by_pull_request: bool


def parse_workflow(text: str) -> Workflow:
    """Reads a workflow's name and its `pull_request` trigger without a YAML dependency.

    Only the shapes these workflows use are understood: a top-level `name:`, a top-level `on:` block, and a
    `pull_request:` key with an optional block `paths:` list. Anything else is treated as "always runs", which can
    only make the wait stricter, never let a missing check through.
    """
    name = re.search(r"^name:\s*(.+?)\s*$", text, re.MULTILINE)
    on_block = re.search(r"^on:\s*\n((?:[ \t]+.*\n|\n)+)", text, re.MULTILINE)
    if not name or not on_block:
        return Workflow(name.group(1) if name else "", None, False)
    block = on_block.group(1)
    trigger = re.search(r"^  pull_request:[ \t]*(.*)$", block, re.MULTILINE)
    if not trigger:
        return Workflow(name.group(1).strip("\"'"), None, False)
    body = block[trigger.end() :]
    following = re.search(r"^  \S", body, re.MULTILINE)
    body = body[: following.start()] if following else body
    paths = re.search(r"^    paths:\s*\n((?:      -.*\n)+)", body + "\n", re.MULTILINE)
    patterns = tuple(re.findall(r"-\s*[\"']?([^\"'\n]+?)[\"']?\s*$", paths.group(1), re.MULTILINE)) if paths else None
    return Workflow(name.group(1).strip("\"'"), patterns, True)


def glob_matches(pattern: str, path: str) -> bool:
    """GitHub's path filter: `**` crosses directories, `*` does not."""
    regex = ""
    i = 0
    while i < len(pattern):
        if pattern.startswith("**/", i):
            regex += "(?:.*/)?"
            i += 3
        elif pattern.startswith("**", i):
            regex += ".*"
            i += 2
        elif pattern[i] == "*":
            regex += "[^/]*"
            i += 1
        else:
            regex += re.escape(pattern[i])
            i += 1
    return re.fullmatch(regex, path) is not None


def expected_workflows(workflows: list[Workflow], changed: list[str]) -> list[str]:
    """Names of the workflows a pull request touching `changed` must run."""
    names = []
    for workflow in workflows:
        if not workflow.triggered_by_pull_request:
            continue
        if workflow.paths is None or any(glob_matches(p, f) for p in workflow.paths for f in changed):
            names.append(workflow.name)
    return sorted(names)


@dataclass(frozen=True)
class Verdict:
    state: str  # "green", "failed", "waiting"
    detail: str


def evaluate(expected: list[str], checks: list[dict], run_workflows: dict[str, str]) -> Verdict:
    """Judges the checks seen on a commit.

    `checks` are check runs (`name`, `status`, `conclusion`); `run_workflows` maps a check name to the workflow
    that produced it, which is how a workflow with a matrix (many check names) is recognised as registered.
    """
    failed = [c["name"] for c in checks if c.get("status") == "completed" and c.get("conclusion") in BAD]
    if failed:
        return Verdict("failed", "failed: " + ", ".join(sorted(failed)))
    registered = set(run_workflows.values()) | {c["name"] for c in checks}
    missing = [name for name in [*expected, *EXTERNAL_CHECKS] if name not in registered]
    if missing:
        return Verdict("waiting", "not yet registered: " + ", ".join(missing))
    unfinished = [c["name"] for c in checks if c.get("status") != "completed"]
    if unfinished:
        return Verdict("waiting", "still running: " + ", ".join(sorted(unfinished)))
    unknown = [c["name"] for c in checks if c.get("conclusion") not in GOOD]
    if unknown:
        return Verdict("failed", "unexpected conclusion: " + ", ".join(sorted(unknown)))
    return Verdict("green", f"{len(checks)} checks passed")


def gh(*args: str) -> str:
    return subprocess.run(["gh", *args], check=True, capture_output=True, text=True).stdout


def pull_request(number: str) -> tuple[str, list[str]]:
    info = json.loads(gh("pr", "view", number, "--json", "headRefOid,files"))
    return info["headRefOid"], [f["path"] for f in info["files"]]


def observed(sha: str) -> tuple[list[dict], dict[str, str]]:
    repo = gh("repo", "view", "--json", "nameWithOwner", "-q", ".nameWithOwner").strip()
    runs = json.loads(gh("api", "--paginate", "--slurp", f"repos/{repo}/commits/{sha}/check-runs?per_page=100"))
    checks = [run for page in runs for run in page["check_runs"]]
    workflow_runs = json.loads(gh("api", f"repos/{repo}/actions/runs?head_sha={sha}&per_page=100"))["workflow_runs"]
    by_name = {}
    for run in workflow_runs:
        by_name[run["name"]] = run["name"]
    return checks, by_name


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("pr")
    parser.add_argument("--timeout", type=int, default=3 * 3600)
    parser.add_argument("--interval", type=int, default=60)
    args = parser.parse_args()

    head, changed = pull_request(args.pr)
    workflows = [parse_workflow(path.read_text()) for path in sorted(WORKFLOWS.glob("*.yml"))]
    expected = expected_workflows(workflows, changed)
    print(f"commit {head[:12]}; expecting workflows: {', '.join(expected)}; plus {', '.join(EXTERNAL_CHECKS)}")

    deadline = time.monotonic() + args.timeout
    last = ""
    while True:
        if pull_request(args.pr)[0] != head:
            print("head commit moved; start again for the new commit", file=sys.stderr)
            return 3
        checks, run_workflows = observed(head)
        verdict = evaluate(expected, checks, run_workflows)
        if verdict.detail != last:
            print(f"[{time.strftime('%H:%M:%S')}] {verdict.state}: {verdict.detail}", flush=True)
            last = verdict.detail
        if verdict.state == "green":
            return 0
        if verdict.state == "failed":
            return 1
        if time.monotonic() > deadline:
            print("timed out waiting for checks", file=sys.stderr)
            return 2
        time.sleep(args.interval)


if __name__ == "__main__":
    sys.exit(main())
