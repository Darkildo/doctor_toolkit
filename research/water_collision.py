#!/usr/bin/env python3
"""Which collision of the game is water: materials whose mask (word 1 of
`EAMaterial`) has the bit 0x8000, and how it goes with the surface number
(docs/formats/havok.md §3.3, docs/analysis/game-bench.md §145).

    doctor-toolkit collision-export GAME -o DIR
    python3 research/water_collision.py DIR
"""
from collections import Counter, defaultdict
from pathlib import Path
import json
import sys

WATER = 0x8000
root = Path(sys.argv[1])


def heights(node, out):
    if isinstance(node, dict):
        out += [v[1] for v in node.get("vertices") or [] if isinstance(v, list)]
        for v in node.values():
            heights(v, out)
    elif isinstance(node, list) and node and isinstance(node[0], dict):
        for v in node:
            heights(v, out)


pairs, oceans, files = Counter(), defaultdict(list), 0
for path in sorted(root.rglob("*.json")):
    data = json.loads(path.read_text())
    files += 1
    words = [m["words"] for m in data.get("materials") or [] if m]
    for surface, mask, *_ in words:
        if mask & WATER or surface == 10:
            pairs[surface, mask] += 1
    if "ocean" in path.parts and any(mask & WATER for _, mask, *_ in words):
        level = []
        heights(data, level)
        oceans[path.parent.relative_to(root)].append((min(level), max(level)))

print(files, "collision files")
print("surface  mask        water  materials")
for (surface, mask), n in pairs.most_common():
    print(f"{surface:7}  {mask:#010x}  {'yes' if mask & WATER else 'no':5}  {n}")
print("meshes of the sea: stream, number, lowest and highest point")
for stream, level in sorted(oceans.items()):
    print(f"  {stream}  {len(level)}  {min(a for a, _ in level):.2f}  {max(b for _, b in level):.2f}")
