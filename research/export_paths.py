"""Cross-check mesh export paths using PC 1.0.789.0 material strings and T0.

Use doctor-toolkit dump GAME --type TYPE --output ROOT/TYPE for material,
mesh, treemodel, metamodel, then python3 research/export_paths.py ROOT.
"""
import argparse
from collections import Counter, defaultdict
from pathlib import Path
import struct

from mesh_paths import name, sdbm, u32
from resource_tables import files

SEP = b"\\"
EXPORT = b"export\\"
MOD = 1 << 32


def append(base, suffix):
    return (base * pow(65599, len(suffix), MOD) + sdbm(suffix)) % MOD


def without(key, suffix):
    return (key - sdbm(suffix)) * pow(65599, -len(suffix), MOD) % MOD


def directories(root):
    labels, dirs, trees = set(), set(), set()
    for path in files(root, "material", 77643):
        data = path.read_bytes()
        at, size = struct.unpack_from("<HH", data, 0x50)
        pool = data[at:at + size].lower().split(b"\0")
        labels.add(pool[0])
        for item in pool:
            if not item.startswith(b"x:/assets/"):
                continue
            path = item.replace(b"/_textures/", b"/textures/")
            if b"/textures/" in path:
                parts = path.split(b"/textures/")[0].split(b"/")
                labels.update(parts)
                for n in range(3, len(parts) + 1):
                    dirs.add(SEP.join(parts[:n]) + SEP)
            labels.add(path.split(b"/")[-1].split(b"_tdf")[0])
    for path in (root / "treemodel").rglob("*.bin"):
        dae = name(path.read_bytes(), 28).lower()
        trees.add(dae.rsplit(SEP, 1)[0] + SEP)
        dirs.add(dae.split(SEP + EXPORT)[0] + SEP)
        labels.update(dae.split(SEP))
    # Use contiguous groups of tokens in material / texture names.
    tokens = set()
    for word in labels:
        parts = word.split(b"_")
        for a in range(len(parts)):
            for b in range(a + 1, len(parts) + 1):
                tokens.add(b"_".join(parts[a:b]))
    return dirs, {t for t in tokens if len(t) >= 3}, trees


def additional():
    # Missing texture directories inferred from other vehicles and slots.
    return {b"x:\\assets\\" + text.encode() + SEP for text in (
        r"vehicles\car_4_door\car50_01\wheels50", r"vehicles\car_4_door\car60_01\wheels60",
        r"vehicles\car_2_door\muscle60_02", r"vehicles\truck_2_door\truck60_heavy02",
        r"chars\male\parts\accessories\badge", r"chars\female\parts\accessories\combat",
        r"chars\male\mobface_parts\accessories\ring_l",
        r"chars\male\mobface_parts\accessories\wrist_r", r"chars\female\shadow",
    )}


def remember(index, key, value):
    if index.setdefault(key, value) != value:
        raise ValueError(f"multiple candidates for {key:08X}")


def read_meshes(root):
    groups, images, models = defaultdict(set), Counter(), {}
    for path in files(root, "mesh", 17622):
        key = int(path.stem.split("_")[-1], 16)
        model = name(path.read_bytes(), 0x20).lower()
        remember(models, key, model)
        parts = path.relative_to(root / "mesh").parts
        group = parts[2] if parts[:2] == ("gf2", "globalfolder") else "other"
        groups[group].add(key)
        images[group, key] += 1
    return groups, images, models


def parts(group, keys, models, dirs):
    candidates = by_hash(dirs | additional())
    matches = {}
    kind = Counter()
    for key in keys:
        model = models[key]
        piece = model.rsplit(b"_", 1)[0]
        suffix = EXPORT + model + b".dae"
        for tail in (piece + SEP + suffix, suffix):
            for folder in candidates.get(without(key, tail), []):
                path = folder + tail
                assert sdbm(path) == key
                if key not in matches:
                    kind[folder in dirs, suffix == tail] += 1
                remember(matches, key, path)
    print(group, "(attested base, direct export)", dict(sorted(kind.items())))
    return matches


def by_hash(strings):
    index = defaultdict(set)
    for text in strings:
        index[sdbm(text)].add(text)
    return index


def difference(label):
    # A = hash(directory + label), B = hash(directory + 'export\\' + label).
    # B - A * 65599**7 depends only on label. Use this to filter candidates.
    return (append(sdbm(EXPORT), label) - sdbm(label) * pow(65599, len(EXPORT), MOD)) % MOD


def related(root, dirs, labels, models):
    tokens = defaultdict(set)
    for label in labels:
        tokens[difference(label)].add(label)
    candidates = by_hash(dirs | {d + b"models\\" for d in dirs})
    pairs = Counter()
    headers = []
    for path in files(root, "metamodel", 12315):
        data = path.read_bytes()
        off = u32(data, 0x34)
        count, = struct.unpack_from("<H", data, 0x58)
        tags = {u32(data, off + i * 32 + 8) for i in range(count)}
        headers.append((*struct.unpack_from("<3I", data, 0x24), 0xCDB9D42B in tags))
        for i in range(count):
            tag, key = struct.unpack_from("<2I", data, off + i * 32 + 8)
            if tag == 0x01961BED and key in models:
                pairs[u32(data, 0x28), key] += 1
    matches, meta, refs = {}, {}, Counter()
    for (source, key), count in pairs.items():
        tail = SEP + models[key] + b".dae"
        a = without(source, b".meta.xml")
        b = without(key, tail)
        delta = (b - a * pow(65599, len(EXPORT), MOD)) % MOD
        for label in tokens.get(delta, []):
            for folder in candidates.get(without(a, label), []):
                xml = folder + label + b".meta.xml"
                dae = folder + EXPORT + label + tail
                assert sdbm(xml) == source and sdbm(dae) == key
                remember(matches, key, dae)
                remember(meta, source, xml)
                refs[key] += count
    print(f"T0: {len(meta)} source ids, {len(matches)} mesh ids, {sum(refs.values())} references")
    previous = Counter(src for _, src, ma, linked in headers if linked and ma)
    assert previous.keys() <= meta.keys()
    print("tree overlap", len(previous), "sources,", sum(previous.values()), "metamodels")
    source_check = {}
    actual_paths = set()
    with_zero = set()
    for actual, src, ma, _ in headers:
        if src in meta:
            if actual == src:
                actual_paths.add(src)
            if not ma:
                with_zero.add(src)
                continue
            base = meta[src].removesuffix(b".meta.xml")
            extensions = (b".ma", b".collision.ma", b".meta.ma", b"_col.ma", b"_01.ma")
            ext = next((e for e in extensions if sdbm(base + e) == ma), b"other")
            remember(source_check, src, ext)
    print("0x2C always zero", len(with_zero - source_check.keys()), "mixed", len(with_zero & source_check.keys()))
    print("sources also used as metamodel ids", len(actual_paths))
    print("source extensions", dict(sorted(Counter(source_check.values()).items())))
    print("source extensions beyond trees",
          dict(sorted(Counter(v for k, v in source_check.items() if k not in previous).items())))
    return matches, refs


def main(root):
    dirs, labels, trees = directories(root)
    groups, images, models = read_meshes(root)
    matches, refs = related(root, dirs, labels, models)
    tree = {k: path for k, path in matches.items() if path.rsplit(SEP, 1)[0] + SEP in trees}
    print("known tree dirs", len(tree), "other T0 refs", sum(v for k, v in refs.items() if k not in tree))
    print("tree images", sum(v for (_, k), v in images.items() if k in tree))
    for group in ("vehicles", "characters"):
        for key, path in parts(group, groups[group], models, dirs).items():
            remember(matches, key, path)
    for group, keys in sorted(groups.items()):
        ok = keys & matches.keys()
        print(group, f"{len(ok)}/{len(keys)} ids",
              f"{sum(images[group, k] for k in ok)}/{sum(images[group, k] for k in keys)} images")
    for a in sorted(groups):
        for b in sorted(groups):
            if a < b:
                common = groups[a] & groups[b]
                print(a, b, "overlap", len(common & matches.keys()), "of", len(common))
    image_count = sum(v for (_, k), v in images.items() if k in matches)
    print("total", len(matches), "of", len(models), "ids,", image_count, "images")
    for key in [0x478F1251, 0x96F96C32, 0x34CECF29]:
        print(f"{key:08X}", matches[key].decode())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    main(parser.parse_args().root)
