"""Build a `treemodel` from Wavefront OBJ geometry (docs/formats/treemodel.md §6).

python3 research/treemodel_build.py make TREE.obj OUTPUT.bin --path "x:\\assets\\my\\tree.dae" \\
    --material bark=07B03712 --material leaf=5BAFEC83 [--height METRES]
python3 research/treemodel_build.py check TREEMODEL_DUMP

Every `usemtl` group of the OBJ is one part. `--material NAME=CRC` gives the
CRC-32 of the lower-case name of a game material. The prefix of the group
name chooses the kind of the part, as the shader of the material needs it:

    trunk...   kind 0, any triangles or polygons, written as one strip
    card...    kind 1, every quad is a leaf that turns to the camera: only its
               centre and half of its longest side are kept
    leaf...    kind 2, quads as they are, seen from the side they face

`check` rebuilds the header of every tree of the game (`doctor-toolkit dump
--type treemodel`) with the rules used here and prints what does not agree.
"""
import argparse
from collections import Counter
import math
from pathlib import Path
import struct
import zlib

MAGIC = 0x54726565


def sdbm(text):
    """Resource id of a tree: SDBM of its lower-case source path."""
    value = 0
    for byte in text.lower().encode("ascii"):
        value = (value * 65599 + byte) & 0xFFFFFFFF
    return value


def read_obj(path):
    points, uvs, normals, groups, name = [], [], [], {}, None
    for number, line in enumerate(path.read_text().splitlines(), 1):
        word, *rest = line.split() or [""]
        if word == "v":
            points.append(tuple(map(float, rest[:3])))
        elif word == "vt":
            uvs.append((float(rest[0]), 1 - float(rest[1])))
        elif word == "vn":
            normals.append(tuple(map(float, rest[:3])))
        elif word == "usemtl":
            name = rest[0]
            groups.setdefault(name, [])
        elif word == "f":
            if name is None:
                raise ValueError(f"line {number}: a face before usemtl")
            face = []
            for corner in rest:
                p, t, n = (corner.split("/") + ["", ""])[:3]
                pick = lambda table, index: table[int(index) - (int(index) > 0)]
                face.append((pick(points, p), pick(uvs, t) if t else (0.0, 0.0), pick(normals, n) if n else None))
            groups[name].append(face)
    return groups


def face_normal(face):
    a, b, c = (corner[0] for corner in face[:3])
    u, v = [y - x for x, y in zip(a, b)], [y - x for x, y in zip(a, c)]
    n = (u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0])
    size = math.sqrt(sum(x * x for x in n)) or 1
    return tuple(x / size for x in n)


def vertex(corner, normal):
    point, uv, own = corner
    n = [min(255, max(0, round(127.5 * (1 + x)))) for x in own or normal]
    return struct.pack("<5f4B", *point, *uv, *n, 255)


def trunk(faces):
    """A strip: every triangle starts at an even place, so none is turned over."""
    order, strip = {}, []
    for face in faces:
        normal = face_normal(face)
        ids = [order.setdefault(vertex(corner, normal), len(order)) for corner in face]
        for i in range(1, len(ids) - 1):
            a, b, c = ids[0], ids[i], ids[i + 1]
            strip += [a, a, a, b, c, c] if strip else [a, b, c, c]
    if len(order) > 65535:
        raise ValueError("a trunk holds at most 65535 vertices: indices have 16 bits")
    data = b"".join(order) + struct.pack(f"<{len(strip)}H", *strip)
    return len(order), len(strip), 0, data


def cards(faces):
    data = bytearray()
    for number, face in enumerate(faces):
        if len(face) != 4:
            raise ValueError("a card group holds quads only")
        centre = [sum(corner[0][k] for corner in face) / 4 for k in range(3)]
        half = max(math.dist(face[i][0], face[i - 1][0]) for i in range(4)) / 2
        for j, uv in enumerate(((0, 0), (0, 1), (1, 1), (1, 0))):
            # The last word was not found to be read; the game holds 216..255 and 1..40 over 255.
            data += struct.pack("<8f", *centre, *uv, half, number % 10 * 4 + j, 1.0 if j in (0, 3) else 1 / 255)
    return len(faces) * 4, 0, 1, bytes(data)


def leaves(faces):
    if any(len(face) != 4 for face in faces):
        raise ValueError("a leaf group holds quads only")
    return len(faces) * 4, 0, 1, b"".join(vertex(c, face_normal(f)) for f in faces for c in f)


def sphere(points):
    low, high = [min(p[k] for p in points) for k in range(3)], [max(p[k] for p in points) for k in range(3)]
    centre = [(a + b) / 2 for a, b in zip(low, high)]
    return centre, max(math.dist(centre, p) for p in points)


def build(groups, path, materials, height=None):
    kinds = (("trunk", 0, trunk), ("card", 1, cards), ("leaf", 2, leaves))
    strings, body, points = path.encode("ascii") + b"\0", b"", []
    for name, faces in groups.items():
        kind, make = next(((k, f) for prefix, k, f in kinds if name.startswith(prefix)), (None, None))
        if kind is None:
            raise ValueError(f"{name}: the group name must start with trunk, card or leaf")
        vertices, indices, quads, data = make(faces)
        body += struct.pack("<7I", kind, 1, materials[name], len(strings), vertices, indices, quads) + data
        body += bytes(-len(body) % 4)
        strings += name.encode("ascii") + b"\0"
        points += [corner[0] for face in faces for corner in face]
    centre, radius = sphere(points)
    top = max(p[1] for p in points) if height is None else height
    head = struct.pack("<9I5f", 2, MAGIC, len(groups), len(groups), zlib.crc32(path.encode("ascii")), 0, 0,
                       56 + len(body), len(strings), *centre, radius, top)
    data = head + body + strings
    return data + bytes(-len(data) % 16)


def check(root):
    found, kinds = Counter(), Counter()
    for file in sorted(root.rglob("*.bin")):
        data = file.read_bytes()
        version, magic, meshes, parts, crc, z0, z1, at, size = struct.unpack_from("<9I", data)
        *centre, radius, height = struct.unpack_from("<5f", data, 36)
        path = data[at:].split(b"\0")[0].decode("ascii")
        p, points, count = 56, [], 0
        for _ in range(parts):
            kind, n, material, _ = struct.unpack_from("<4I", data, p)
            p += 16
            for _ in range(n):
                v, i, q = struct.unpack_from("<3I", data, p)
                step = 32 if kind == 1 else 24
                points += [struct.unpack_from("<3f", data, p + 12 + k * step) for k in range(v)]
                p = (p + 12 + v * step + 2 * i + 3) & ~3
                count += 1
            kinds[kind, f"{material:08X}"] += 1
        top = max(q[1] for q in points)
        far = max(math.dist(centre, q) for q in points)
        found["trees"] += 1
        found["header"] += (version, magic, meshes, z0, z1, at) == (2, MAGIC, count, 0, 0, p)
        found["crc of the path"] += crc == zlib.crc32(path.encode("ascii"))
        found["id of the path"] += file.stem.endswith(f"{sdbm(path):08x}")
        found["sphere holds the centres"] += far <= radius + 1e-3
        found["height = top"] += abs(height - top) < 1e-3
        found["height >= top"] += height >= top - 1e-3
        found["height = 2 * centre.y"] += abs(height - 2 * centre[1]) < 1e-2
        found["height = centre.y + radius"] += abs(height - centre[1] - radius) < 1e-2
    print(dict(found))
    for kind in range(3):
        print("kind", kind, "materials", {m: n for (k, m), n in kinds.most_common() if k == kind})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="action", required=True)
    one = sub.add_parser("make")
    one.add_argument("obj", type=Path)
    one.add_argument("output", type=Path)
    one.add_argument("--path", required=True)
    one.add_argument("--material", action="append", default=[], metavar="GROUP=CRC")
    one.add_argument("--height", type=float)
    sub.add_parser("check").add_argument("root", type=Path)
    args = parser.parse_args()
    if args.action == "check":
        check(args.root)
    else:
        materials = {k: int(v, 16) for k, v in (item.split("=") for item in args.material)}
        groups = read_obj(args.obj)
        if set(groups) - set(materials):
            parser.error(f"no --material for {', '.join(sorted(set(groups) - set(materials)))}")
        with args.output.open("xb") as file:
            file.write(build(groups, args.path, materials, args.height))
        print(f"id {sdbm(args.path):08x}")
