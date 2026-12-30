#!/usr/bin/env python3
"""Hashes of the export folders of the meshes, without the text of the paths.

The id of a mesh is the SDBM hash of FOLDER\\NAME.dae in lower case. The hash
runs from left to right, so the id and the name give the hash of the folder.
Meshes with different names and one folder hash confirm the rule (geometry.md §1).

  doctor-toolkit dump --type mesh --output OUT/mesh GAME
  python3 research/mesh_folders.py OUT [--list]
"""
import argparse
import re
from collections import defaultdict
from pathlib import Path

from mesh_paths import name, sdbm

MOD = 1 << 32
STATE = re.compile(rb"(_lod\d+|_dmg\d+)+$")


def folder(key, tail):
    return (key - sdbm(tail)) * pow(65599, -len(tail), MOD) % MOD


def shared(names, tail):
    """Folders with meshes of at least two names: hash -> ids."""
    found = defaultdict(set)
    for key, label in names.items():
        found[folder(key, tail(label))].add(key)
    return {h: keys for h, keys in found.items() if len({names[k] for k in keys}) > 1}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("root", type=Path)
    parser.add_argument("--list", action="store_true", help="print every folder with its meshes")
    args = parser.parse_args()
    names = {}
    for path in (args.root / "mesh").rglob("*.bin"):
        label = name(path.read_bytes(), 0x20).lower()
        if names.setdefault(int(path.stem.split("_")[-1], 16), label) != label:
            raise SystemExit(f"two names for {path}")
    base = lambda n: STATE.sub(b"", n)
    rules = (
        ("FOLDER\\NAME.dae", lambda n: b"\\" + n + b".dae"),
        ("FOLDER\\NAME\\export\\NAME.dae", lambda n: b"\\" + n + b"\\export\\" + n + b".dae"),
        ("FOLDER\\BASE\\export\\NAME.dae", lambda n: b"\\" + base(n) + b"\\export\\" + n + b".dae"),
        ("FOLDER\\BASE\\NAME.dae", lambda n: b"\\" + base(n) + b"\\" + n + b".dae"),
    )
    seen = set()
    for title, tail in rules:
        groups = shared(names, tail)
        keys = set().union(*groups.values())
        print(f"{title}: {len(groups)} folders, {len(keys)} ids, {len(keys - seen)} new")
        seen |= keys
        if args.list and title == rules[0][0]:
            for h, ids in sorted(groups.items()):
                print(f"  {h:08X}", " ".join(sorted(f"{names[k].decode()}={k:08X}" for k in ids)))
    print(f"confirmed {len(seen)} of {len(names)} mesh ids")


if __name__ == "__main__":
    main()
