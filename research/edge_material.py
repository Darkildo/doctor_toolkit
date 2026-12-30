#!/usr/bin/env python3
"""Which collision bodies carry the edge bits 0x20 and 0x40 of the material
mask (word 1 of EAMaterial) and how deep the drop beside them is,
docs/analysis/game-bench.md §150.5.

Input: a directory made by
    doctor-toolkit collision-export "$EARS_GF2_DIR" -o DIR

Usage: edge_material.py DIR

The drop is a rough upper estimate: the largest difference between the top of
the marked body and the lowest vertex of any body within 4-6 m of it. Only
bodies exported in world coordinates take part (vertices 60 m or more from the
origin). It compares the two bits, it does not measure a particular edge.
"""
import collections
import glob
import json
import os
import sys

MATERIAL = 0x2F8D528A  # hkpEntity property: number of the material, from 1


def vertices(shape, out):
    if isinstance(shape, dict):
        found = shape.get("vertices")
        if isinstance(found, list) and found and isinstance(found[0], list):
            out += [v[:3] for v in found]
        for key, value in shape.items():
            if key != "vertices":
                vertices(value, out)
    elif isinstance(shape, list):
        for value in shape:
            vertices(value, out)


def main(root):
    total, marked = 0, collections.Counter()
    ground = collections.defaultdict(lambda: collections.defaultdict(list))
    edges = []
    for path in sorted(glob.glob(os.path.join(root, "**", "*.json"), recursive=True)):
        with open(path, encoding="utf-8") as f:
            data = json.load(f)
        city = tuple(os.path.relpath(path, root).split(os.sep)[:2])
        materials = data["materials"] or []
        total += sum(m is not None for m in materials)
        for m in materials:
            if m and m["words"][1] & 0x60:
                marked[m["words"][1] & 0x60] += 1
        for system in data["systems"]:
            for body in system["bodies"]:
                points = []
                vertices(body["shape"], points)
                if not points or max(abs(p[0]) + abs(p[2]) for p in points) < 60:
                    continue
                for x, y, z in points:
                    ground[city][int(x // 2), int(z // 2)].append(y)
                number = next((p["value"] for p in body["properties"] or [] if p["key"] == MATERIAL), 0)
                if 0 < number <= len(materials) and materials[number - 1]:
                    bit = materials[number - 1]["words"][1] & 0x60
                    if bit:
                        edges.append((city, bit, points))
    print("%d materials; with 0x20: %d, with 0x40: %d, with both: %d" % (
        total, marked[0x20], marked[0x40], marked[0x60]))
    drops = collections.defaultdict(list)
    for city, bit, points in edges:
        top = collections.defaultdict(lambda: -1e9)
        for x, y, z in points:
            key = int(x // 2), int(z // 2)
            top[key] = max(top[key], y)
        best = 0
        for (cx, cz), high in top.items():
            low = [y for dx in range(-2, 3) for dz in range(-2, 3)
                   for y in ground[city].get((cx + dx, cz + dz), ()) if y <= high]
            best = max(best, high - min(low))
        drops["city" if city[0] == "gf2" else "multiplayer", bit].append(best)
    for (where, bit), values in sorted(drops.items()):
        values.sort()
        at = [values[int(q * (len(values) - 1))] for q in (0.1, 0.5, 0.9)]
        print("%-11s 0x%02X: %d bodies, drop 10%% %.1f, median %.1f, 90%% %.1f m; under 3 m: %d%%" % (
            where, bit, len(values), *at, 100 * sum(v < 3 for v in values) / len(values)))


if __name__ == "__main__":
    main(sys.argv[1])
