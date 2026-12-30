#!/usr/bin/env python3
"""Compare the four AI rule lists with stock gf2/globals_global (PC 1.0.789.0).

Arguments: the exported SimGroup JSON, optionally one or more JSON arrays
of [name_hash, action, alarm, list_number] unsigned integer rows. Read the
first three words at rule+0x50, number the four lists from 1. See §137.
"""
import argparse
from collections import Counter
import json
from pathlib import Path

from class_handlers import sdbm_lower

CLASSES = {"d4e81ecc": "NPCActionOption", "81f70997": "NPCDesignerActionOption"}


def expected(group):
    if group["stream"] != "gf2/globals_global":
        raise ValueError("expected gf2/globals_global")
    rows = Counter()
    levels = Counter()
    for obj in group["objects"]:
        packets = [p for p in obj["packets"] if p["class"] == "d4e81ecc"]
        if not packets and obj["class"] not in CLASSES:
            continue
        if len(packets) != 1 or obj["class"] not in CLASSES:
            raise ValueError("unexpected NPCActionOption class or packet count")
        attrs = {a["index"]: a["value"] for a in packets[0]["attrs"]}
        alarm = attrs[2]
        level = alarm if alarm in (2, 3, 4) else 1
        rows[sdbm_lower(attrs[0]), attrs[1], alarm, level] += 1
        levels[obj["class"], level] += 1
    if not rows:
        raise ValueError("no rules found")
    return rows, levels


def compare(reference, observed):
    actual = Counter()
    for row in observed:
        if (not isinstance(row, list) or len(row) != 4
                or any(type(v) is not int or not 0 <= v < 2**32 for v in row)):
            raise ValueError("expected four unsigned words per row")
        actual[tuple(row)] += 1
    if actual != reference:
        missing = sum((reference - actual).values())
        extra = sum((actual - reference).values())
        raise ValueError(f"missing {missing}, extra {extra}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("group", type=Path)
    parser.add_argument("samples", type=Path, nargs="*")
    args = parser.parse_args()
    reference, levels = expected(json.loads(args.group.read_text(encoding="utf-8")))
    for cls, name in CLASSES.items():
        print(name, *(levels[cls, n] for n in range(1, 5)))
    print(f"{sum(reference.values())} rules, {len(reference)} distinct")
    for sample in args.samples:
        compare(reference, json.loads(sample.read_text(encoding="utf-8")))
        print(f"{sample.name}: all rows match (including duplicates)")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError) as error:
        raise SystemExit(str(error))
