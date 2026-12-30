#!/usr/bin/env python3
"""How far the vertices of a character move by the shifts of a pad file
(docs/analysis/game-bench.md §150.7).

Usage: face_weights.py CHARACTER.glb...   (from 'doctor-toolkit partsdb character')

For each of the 16 face bones prints the number of vertices tied to it and the
largest weight. A shift of one bone moves a vertex by shift * weight.
"""
import json
import struct
import sys

BONES = ("corrugator_l", "corrugator_r", "frontalis_l", "frontalis_r", "orboris_tm", "orboris_tl",
         "orboris_cl", "orboris_bl", "orboris_bm", "orboris_br", "orboris_cr", "orboris_tr",
         "levatlabsup_l", "levatlabsup_r", "cheek_ul", "cheek_ur", "m_mandible", "levatpalp_l",
         "levatpalp_r", "orboculi_l", "orboculi_r")
SIZES = {5121: (1, "B", 255.0), 5123: (2, "H", 65535.0), 5126: (4, "f", 1.0)}


def accessor(doc, blob, index, integer=False):
    a = doc["accessors"][index]
    view = doc["bufferViews"][a["bufferView"]]
    size, code, scale = SIZES[a["componentType"]]
    n = {"VEC4": 4, "VEC3": 3, "SCALAR": 1}[a["type"]]
    step = view.get("byteStride") or size * n
    at = view.get("byteOffset", 0) + a.get("byteOffset", 0)
    for i in range(a["count"]):
        row = struct.unpack_from("<%d%s" % (n, code), blob, at + i * step)
        yield row if integer or code == "f" else tuple(v / scale for v in row)


def main(paths):
    for path in paths:
        data = open(path, "rb").read()
        size = struct.unpack_from("<I", data, 12)[0]
        doc, blob = json.loads(data[20:20 + size]), data[28 + size:]
        found, total = {}, 0
        for node in doc["nodes"]:
            if "mesh" not in node or "skin" not in node:
                continue
            joints = [doc["nodes"][j].get("name", "").lower() for j in doc["skins"][node["skin"]]["joints"]]
            for prim in doc["meshes"][node["mesh"]]["primitives"]:
                at = prim["attributes"]
                if "JOINTS_0" not in at:
                    continue
                total += doc["accessors"][at["POSITION"]]["count"]
                for bones, weights in zip(accessor(doc, blob, at["JOINTS_0"], True), accessor(doc, blob, at["WEIGHTS_0"])):
                    for b, w in zip(bones, weights):
                        if w > 0 and joints[b] in BONES:
                            found.setdefault(joints[b], []).append(w)
        print("%s: %d vertices" % (path.rsplit("/", 1)[-1], total))
        for bone in BONES:
            if bone in found:
                w = found[bone]
                print("  %-14s %3d vertices, largest weight %.2f, mean %.2f" % (bone, len(w), max(w), sum(w) / len(w)))


if __name__ == "__main__":
    main(sys.argv[1:])
