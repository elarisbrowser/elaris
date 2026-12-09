#!/usr/bin/env python3
"""Makes two report files comparable: masks what differs on every run, and sorts.

    normalize.py FILE > normalized.jsonl

The collector's port (in URLs) and the `time` of a `worker-start` report are run-specific.
"""

import json
import re
import sys


def normalize(line):
    report = json.loads(line)
    if report["key"] == "worker-start" and isinstance(report["value"], dict):
        report["value"] = {**report["value"], "time": 0}
    text = json.dumps(report, sort_keys=True, separators=(",", ":"))
    return re.sub(r"127\.0\.0\.1:\d+", "127.0.0.1:PORT", text)


if __name__ == "__main__":
    with open(sys.argv[1]) as reports:
        for line in sorted(normalize(line) for line in reports if line.strip()):
            print(line)
