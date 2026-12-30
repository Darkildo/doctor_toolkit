"""Compare PC v14 metamodel name fields with the actual stream paths.

python3 research/metamodel_names.py METAMODEL_DUMP [TREEMODEL_DUMP]

Use doctor-toolkit dump --type metamodel. A match with a variant of the
stream name is only a candidate, even if its SDBM id is an exact match.
"""
import argparse
from collections import Counter, defaultdict
from pathlib import Path
import re
import struct


def name_id(name):
    value = 0
    for byte in name.lower().encode("ascii"):
        value = (65599 * value + byte) & 0xFFFFFFFF
    return value


def classify(name, stream):
    if name == name_id("metamodel"):
        return "metamodel"
    if name == name_id(stream):
        return "exact stream"
    match = re.fullmatch(r"(terrain|filler|venue|building)_?(\d+)(?:_.*)?", stream)
    if match:
        kind, number = match.groups()
        for separator in ("", "_"):
            for width in range(1, 4):
                candidate = kind + separator + str(int(number)).zfill(width)
                if name == name_id(candidate):
                    return "numbered candidate"
    return "unmatched"


def tree_names(root):
    """Use only the original source path field from a treemodel."""
    names = {}
    if root is None:
        return names
    for path in root.rglob("*.bin"):
        data = path.read_bytes()
        if struct.unpack_from("<2I", data) != (2, 0x54726565):
            raise ValueError(path)
        offset, size = struct.unpack_from("<II", data, 28)
        dae = data[offset:offset + size].split(b"\0")[0].decode("ascii").lower()
        head, sep, tail = dae.partition("\\export\\")
        if not sep or "\\" not in tail:
            raise ValueError(path)
        names[name_id(dae)] = head + "\\" + tail.rsplit("\\", 1)[0]
    if not names:
        raise ValueError("no treemodel paths found")
    return names


EXTENSIONS = (".collision.ma", ".ma", ".meta.ma", "_col.ma")


def source_extension(original, source, suffix=".meta.xml", extensions=EXTENSIONS):
    """Check the SDBM suffix relation even when no path is stored."""
    modulus = 1 << 32
    base = (original - name_id(suffix)) * pow(65599, -len(suffix), modulus) % modulus
    for ext in extensions:
        if (base * 65599 ** len(ext) + name_id(ext)) % modulus == source:
            return ext
    return "unmatched"


def direct_path(data, trees, original, source):
    """Test full strings from the tree referenced by this very metamodel."""
    t0 = struct.unpack_from("<I", data, 0x34)[0]
    n = struct.unpack_from("<H", data, 0x58)[0]
    names = set()
    for i in range(n):
        kind, guid = struct.unpack_from("<II", data, t0 + 32 * i + 8)
        if kind == 0xCDB9D42B and guid in trees:
            names.add(trees[guid])
    if not names:
        return None
    if len(names) != 1:
        raise ValueError(f"{original:08X}: multiple tree names")
    base = names.pop()
    if name_id(base + ".meta.xml") != original:
        raise ValueError(f"{original:08X}: name mismatch")
    return next((ext for ext in EXTENSIONS if name_id(base + ext) == source), "unmatched")


def survey(root, trees):
    by_suffix, by_path = Counter(), Counter()
    counts, examples, variants = Counter(), Counter(), Counter()
    fields, sources = defaultdict(set), defaultdict(set)
    for path in root.rglob("*.bin"):
        data = path.read_bytes()
        if struct.unpack_from("<2I", data) != (0x4D4D646C, 14):
            raise ValueError(path)
        name, _, original, source = struct.unpack_from("<4I", data, 32)
        group = classify(name, path.parent.name)
        counts[group, bool(source)] += 1
        for word in ("terrain0", "terrain02", "filler_117"):
            if name == name_id(word):
                examples[word, group] += 1
        if source:
            ordinary = source_extension(original, source)
            by_suffix[ordinary, original] += 1
            if ordinary == "unmatched":
                for left, right in [("_glow.meta.xml", ".collision.ma"),
                                    ("_des.meta.xml", ".collision.ma"),
                                    (".meta.xml", "_01.ma")]:
                    if source_extension(original, source, left, (right,)) == right:
                        variants[left + " -> " + right, original] += 1
                        break
                else:
                    variants["unmatched", original] += 1
            if trees:
                ext = direct_path(data, trees, original, source)
                if ext:
                    by_path[ext, original] += 1
            fields[original].add(source)
            sources[source].add(original)
    if not counts:
        raise ValueError("no metamodel resources found")
    for label, rows in [("by suffix", by_suffix), ("by path", by_path), ("extra variants", variants)]:
        for ext in sorted({e for e, _ in rows}):
            sizes = [n for (e, _), n in rows.items() if e == ext]
            print(label, ext, "original ids", len(sizes), "resources", sum(sizes))
    print("0x20 match, nonzero 0x2C", sorted(counts.items()))
    print("examples", sorted(examples.items()))
    print("unique 0x2C per 0x28", sorted(Counter(map(len, fields.values())).items()))
    print("unique 0x28 per 0x2C", sorted(Counter(map(len, sources.values())).items()))
    for key in sorted(sources):
        if len(sources[key]) > 1:
            print(f"{key:08X}", " ".join(f"{n:08X}" for n in sorted(sources[key])))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("metamodel", type=Path)
    parser.add_argument("treemodel", type=Path, nargs="?")
    args = parser.parse_args()
    survey(args.metamodel, tree_names(args.treemodel))
