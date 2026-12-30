"""Audit all four vertices of PC rotating leaves or make the §125 tree.

python3 research/treemodel_probe.py audit TREEMODEL_DUMP
python3 research/treemodel_probe.py make OUTPUT --shade 1 --size 0.39

python3 research/treemodel_probe.py measure RUN_DIR [RUN_DIR ...]

Use doctor-toolkit dump --type treemodel.  The test tree replaces 3720cd90
in gf2/queens/local and refers to the same bark and leaf materials.
"""
import argparse
from collections import Counter
import math
from pathlib import Path
import struct
import zlib


def audit(root):
    counts, corners, offsets = Counter(), [set() for _ in range(4)], Counter()
    pairs = Counter()
    for path in root.rglob("*.bin"):
        data = path.read_bytes()
        version, magic, meshes, parts = struct.unpack_from("<4I", data)
        if (version, magic) != (2, 0x54726565):
            raise ValueError(path)
        counts["trees"] += 1
        p = 56
        for _ in range(parts):
            kind, n = struct.unpack_from("<II", data, p)
            p += 16
            for _ in range(n):
                meshes -= 1
                v, i, q = struct.unpack_from("<3I", data, p)
                p += 12
                if kind == 1:
                    if i or not q or v % 4:
                        raise ValueError(path)
                    counts["crowns"] += 1
                    for start in range(0, v, 4):
                        counts["leaves"] += 1
                        values = []
                        for j in range(4):
                            vertex = struct.unpack_from("<8f", data, p + 32 * (start + j))
                            k = round(255 * vertex[7])
                            if abs(k / 255 - vertex[7]) > 1e-7 or vertex[6] % 4 != j:
                                raise ValueError((path, vertex))
                            values.append(k)
                            corners[j].add(k)
                            if j == 0:
                                v0 = vertex[4]
                                offsets[round(v0, 6)] += 1
                            if vertex[3] != int(j >= 2) or abs(vertex[4] - v0 - int(j in (1, 2))) > 1e-6:
                                raise ValueError((path, vertex))
                        a, b, c, d = values
                        pairs["0=3"] += a == d
                        pairs["1=2"] += b == c
                        pairs["0+1=256"] += a + b == 256
                        pairs["3+2=256"] += d + c == 256
                p = (p + v * (32 if kind == 1 else 24) + 2 * i + 3) & ~3
        if meshes or p != struct.unpack_from("<I", data, 28)[0]:
            raise ValueError(path)
    if not counts["leaves"]:
        raise ValueError("no rotating leaves")
    print(dict(counts), "first v", sorted(offsets.items()))
    print("pairs", dict(pairs))
    print("corner: min, max, distinct", [(min(c), max(c), len(c)) for c in corners])


def make(shade, size):
    """Trunk as a triangle strip, nine separate camera-facing leaf quads."""
    path = rb"x:\assets\_library\objects\plants_trees\trees\tree_generic05\export\tree_generic05\model_high.dae"
    strings = path + b"\0leaves\0trunk\0"
    parts = bytearray(struct.pack("<7I", 1, 1, 0x5BAFEC83, len(path) + 1, 36, 0, 1))
    for leaf in range(9):
        x, y = 1.15 * (leaf % 3 - 1), 2.0 + leaf // 3
        for j, (u, v) in enumerate(((0, 0), (0, 1), (1, 1), (1, 0))):
            parts += struct.pack("<8f", -0.5 * x, y, 0.866 * x, u, v, size, leaf * 4 + j, shade)
    parts += struct.pack("<7I", 0, 1, 0x07B03712, strings.index(b"trunk"), 18, 18, 0)
    for i in range(9):
        a = i * math.pi / 4
        x, z = math.cos(a), math.sin(a)
        for y in (0, 4):
            parts += struct.pack("<5f4B", 0.14 * x, y, 0.14 * z, i / 8, 1 - y / 2,
                                 round(127.5 * (1 + x)), 128, round(127.5 * (1 + z)), 255)
    parts += struct.pack("<18H", *range(18))
    header = struct.pack("<9I5f", 2, 0x54726565, 2, 2, zlib.crc32(path), 0, 0,
                         56 + len(parts), len(strings), 0, 2, 0, 3.2, 4.5)
    data = header + parts + strings
    return data + bytes(-len(data) % 16)


def measure(folder):
    """Fixed camera, 1024 x 768. Right-hand leaf of the middle row."""
    from PIL import Image

    shots = sorted(folder.glob("shot*.png"))
    if len(shots) != 4:
        raise ValueError(f"{folder}: expected four screenshots")
    for path in shots:
        with Image.open(path) as image:
            if image.size != (1024, 768):
                raise ValueError(path)
            patch = image.crop((451, 67, 580, 164)).convert("RGB")
            selected = [r + g + b for r, g, b in patch.getdata() if g > b and r < 130]
            level = sum(selected) / (3 * len(selected)) if selected else float("nan")
            print(folder.name, path.stem, len(selected), f"{level:.1f}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("audit").add_argument("root", type=Path)
    sub.add_parser("measure").add_argument("runs", type=Path, nargs="+")
    tree = sub.add_parser("make")
    tree.add_argument("output", type=Path)
    tree.add_argument("--size", type=float, default=0.39)
    tree.add_argument("--shade", type=int, choices=[0, 1], default=1)
    args = parser.parse_args()
    if args.action == "audit":
        audit(args.root)
    elif args.action == "measure":
        for run in args.runs:
            measure(run)
    else:
        if not 0 <= args.size <= 0.5:
            parser.error("size must be between 0 and 0.5")
        with args.output.open("xb") as file:
            file.write(make(args.shade, args.size))
