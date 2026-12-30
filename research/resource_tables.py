#!/usr/bin/env python3
"""Check the lookup tables against complete PC 1.0.789.0 resource dumps.

For each type in ism vfx mnl material materialswaplistresource lighttoc mix rcb tg4h
run: doctor-toolkit dump GAME --type TYPE --output ROOT/TYPE
Then: python3 research/resource_tables.py ROOT
"""

import argparse
import collections
from pathlib import Path
import struct
import zlib

from name_candidates import sdbm


def files(root, tag, count):
    paths = sorted((root / tag).rglob("*.bin"))
    assert len(paths) == count, (tag, len(paths), count)
    return paths


def u32(data, at):
    return struct.unpack_from("<I", data, at)[0]


def impacts(root):
    data = files(root, "ism", 1)[0].read_bytes()
    magic, key, version, rows, cols, n, grid, fx, events, surfaces = struct.unpack_from(
        "<II4H4I", data
    )
    assert (magic, version, rows, cols, n) == (0x5BA08CAA, 3, 92, 36, 227)
    assert grid + rows * cols * 2 == fx and fx + n * 32 == events
    assert events + rows * 8 == surfaces and surfaces + cols * 8 == len(data)

    def lookup(at, count):
        pairs = list(struct.iter_unpack("<II", data[at:at + count * 8]))
        assert pairs == sorted(pairs) and len(dict(pairs)) == count
        assert sorted(i for _, i in pairs) == list(range(count))
        return dict(pairs)

    row = lookup(events, rows)
    col = lookup(surfaces, cols)
    assert list(col) == [*range(1, 28), *range(100, 109)]
    ids = {int(p.stem.split("_")[-1], 16) for p in files(root, "vfx", 10113)}
    outputs = []
    for words in struct.iter_unpack("<8I", data[fx:events]):
        assert words == (words[0],) * 4 + (0,) * 4
        outputs.append(words[0])
    assert len(set(outputs)) == n and set(outputs) <= ids
    cells = struct.unpack_from(f"<{rows * cols}H", data, grid)
    assert set(cells) == set(range(n))
    print(f"ism {key:08x}: {rows} x {cols}, {n} vfx, {cells.count(0)} cells use index 0")
    for event in ("fist", "kick", "footstep_male_step_hard", "body_fall"):
        i = row[sdbm(event)]
        sample = {s: f"{outputs[cells[i * cols + col[s]]]:08x}" for s in (3, 7, 10)}
        print(f"  row {i} {event}: {sample}")


def materials(root):
    data = files(root, "mnl", 1)[0].read_bytes()
    version, n, p, q = struct.unpack_from("<HHII", data)
    assert version == 1 and p == q == 0 and len(data) == 12 + n * 6
    keys = struct.unpack_from(f"<{n}I", data, 12)
    indices = struct.unpack_from(f"<{n}H", data, 12 + 4 * n)
    assert list(keys) == sorted(set(keys)) and sorted(indices) == list(range(1, n + 1))
    names = set()
    for path in files(root, "material", 77643):
        data = path.read_bytes()
        names.add(u32(data, 8))
        assert u32(data, 8) == u32(data, 12)
    assert names <= set(keys)
    print(f"mnl: {n} keys, {len(names)} in material, {n - len(names)} other")

    third = set()
    lists = pairs = 0
    references = set()
    for path in files(root, "materialswaplistresource", 188):
        data = path.read_bytes()
        magic, p, q, n = struct.unpack_from("<4I", data)
        assert magic == 0x1008 and p == q == 0
        lists += n
        values = set()
        for start in struct.unpack_from(f"<{n}I", data, 16):
            size = u32(data, start)
            pairs += size
            for i in range(size):
                a, b, c = struct.unpack_from("<III", data, start + 4 + i * 12)
                references.update((a, b))
                values.add(c)
        assert len(values) == 1
        third.update(values)
    assert len(third) == 188
    print(f"swaps: {lists} lists, {pairs} pairs, {len(third)} different third words")
    print(f"  {len(references)} distinct names, {len(references - set(keys))} outside mnl")


def lights(root):
    types = collections.Counter()
    guids = set()
    error = 0.0
    for path in files(root, "lighttoc", 30):
        data = path.read_bytes()
        magic, version, a, b, n, m = struct.unpack_from("<HHIIHH", data)
        assert (magic, version, a) == (0x40F2, 5, 16)
        assert b == (16 + 160 * n if m else 0)
        assert len(data) == 16 + 160 * n + 304 * m
        for start, count, size in ((a, n, 160), (b, m, 304)):
            for at in range(start, start + size * count, size):
                guids.add(data[at:at + 16])
                types[size, data[at + 0x54]] += 1
                if size == 304:
                    assert data[at + 0x84:].startswith(b"earsboxlight_")
                    mat = struct.unpack_from("<16f", data, at + 0xA0)
                    inv = struct.unpack_from("<16f", data, at + 0xE0)
                    for i in range(4):
                        for j in range(4):
                            v = sum(mat[4*i+k] * inv[4*k+j] for k in range(4))
                            error = max(error, abs(v - int(i == j)))
    assert error < 1e-4 and len(guids) == sum(types.values())
    print(f"lighttoc: {len(guids)} GUIDs, (size, type) {sorted(types.items())}, max error {error:.2g}")


def mixes(root):
    counts = collections.Counter()
    for path in files(root, "mix", 43):
        data = path.read_bytes()
        body = u32(data, 8)
        at = body + u32(data, body + 0x2C)
        for _ in range(u32(data, body + 0x28)):
            row = struct.unpack_from("<8fII", data, at + 4)
            assert row[4:6] == (0.0, -1.0) and row[6] == row[7]
            counts[row[0] == -1, row[1] == -1, row[2]] += 1
            at += row[9]
    print(f"mix: {sum(counts.values())} channels, (0 unset, 1 unset, 2) {sorted(counts.items())}")


def rigs(root):
    masks = set()
    rig_ids = collections.Counter()
    bone_ids = set()
    records = 0
    for path in files(root, "rcb", 122):
        data = path.read_bytes()
        rig_ids[u32(data, 8)] += 1
        for i in range(u32(data, 0x18)):
            at = u32(data, 0x1C) + i * 24
            lookup = u32(data, at + 20)
            bone_ids.update(u32(data, lookup + j * 20) for j in range(u32(data, at + 8)))
        for i in range(u32(data, 0x20)):
            key, ptr = struct.unpack_from("<II", data, u32(data, 0x24) + 8 * i)
            start, bits = struct.unpack_from("<II", data, ptr)
            mask = data[start:start + 4 * ((bits + 31) // 32)]
            value = 0
            for byte in mask:
                value = (65599 * value + byte) & 0xFFFFFFFF
            assert key == value
            masks.add(key)
            records += 1
    names = Path(__file__).resolve().parents[1] / "data/gf2/bone_names.txt"
    known = {sdbm(s) for s in names.read_text().splitlines() if s and not s.startswith("#")}
    assert known <= bone_ids
    print(f"rcb: {records} sets, {len(masks)} masks, {len(known)} of {len(bone_ids)} bones named")
    candidates = "puppet puppet_fem van60_01 van60_02 jeep60_01 wagon60_01 thug60_01 truck60_pickup01 sport_sedan50".split()
    for prefix, first, last in (("sedan60_", 0, 3), ("truck60_heavy", 1, 2),
                                ("sportscar60_", 1, 2), ("muscle60_", 1, 3)):
        candidates.extend(f"{prefix}{i:02}" for i in range(first, last + 1))
    assert {sdbm(s) for s in candidates} <= rig_ids.keys()
    print(f"  rig keys: {len(candidates)} of {len(rig_ids)}, puppet {rig_ids[sdbm('puppet')]}, "
          f"puppet_fem {rig_ids[sdbm('puppet_fem')]}")


def textures(root):
    names = collections.defaultdict(set)
    for path in files(root, "tg4h", 28246):
        data = path.read_bytes()
        package, name = (data[u32(data, at):].split(b"\0")[0] for at in (0, 24))
        assert zlib.crc32(package + name) == u32(data, 20) == int(path.stem.split("_")[-1], 16)
        names[name].add(package)
    print(f"tg4h: {len(names)} names, {sum(map(len, names.values()))} package/name pairs")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    folder = parser.parse_args().root
    for check in (impacts, materials, lights, mixes, rigs, textures):
        check(folder)
