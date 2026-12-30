#!/usr/bin/env python3
"""Check the four doctor_platform.log files of game-bench §115.

Usage: python3 research/check_hook_claim.py OUT
OUT/{ab0,ab1,ba1,ba0}/doctor_platform.log must each contain one run.
"""

import argparse
import difflib
from pathlib import Path


def expected(order, enabled):
    for index, name in enumerate(order):
        before = -3 if enabled and index else 0
        if enabled:
            original = "00000000" if index else "0040cfc0"
            yield f"{name} before={before} result={before} original={original}"
        last = -3 if enabled else 0
        yield (f"{name} before={before} last={last} next=0 "
               "live=-3 crash=-3 render=-3 platform=-3")
    for index, name in enumerate(order):
        calls = 30 if enabled and not index else 0
        yield f"{name} ticks=30 calls={calls} messages=30"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path)
    args = parser.parse_args()
    for run in ("ab0", "ab1", "ba1", "ba0"):
        path = args.out / run / "doctor_platform.log"
        log = path.read_text(encoding="utf-8").splitlines()
        marker = "mod: probe "
        got = [line.partition(marker)[2] for line in log if marker in line]
        want = list(expected(run[:2].upper(), run.endswith("1")))
        if got != want:
            diff = difflib.unified_diff(want, got, "expected", str(path), lineterm="")
            raise SystemExit("\n".join(diff))
        print(f"{run}: OK")


if __name__ == "__main__":
    main()
