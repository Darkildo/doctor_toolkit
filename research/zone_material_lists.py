#!/usr/bin/env python3
"""Check ZoneRenderLOD list numbers against material swap resources by stream.

Run on the PC 1.0.789.0 data:
    doctor-toolkit dump --type simgroup -o sg GAME
    doctor-toolkit dump --type materialswaplistresource -o swaps GAME
    doctor-toolkit search --keys --limit 0 GAME type:materialswaplistresource > keys.txt
    python3 research/zone_material_lists.py sg swaps keys.txt

Count objects separately from packets. Several objects can share a packet.
The resource id below identifies an object in the same stream. The reader
of ZoneRenderLOD.0 selects by stream and list number (resource-tables.md §3).
"""
from collections import Counter, defaultdict
from pathlib import Path
import struct
import sys

from simgroup_survey import packets, rel

ZONE_LOD = 0xF5D7AEFF
ZONE_WORLD = 0x0CC92646


def u32(data, offset):
    return struct.unpack_from("<I", data, offset)[0]


def check(groups, swaps, keys):
    ids = {}
    for line in keys.read_text().splitlines():
        if ":materialswaplistresource:" in line:
            stream, _, value = line.split(":")
            assert stream not in ids, stream
            ids[stream] = struct.pack("<4I", *(int(n, 16) for n in value.split(".")))
    sizes = {}
    for file in swaps.rglob("*_materialswaplistresource_*.bin"):
        stream = file.parent.relative_to(swaps).as_posix()
        data = file.read_bytes()
        assert stream not in sizes and u32(data, 0) == 0x1008, stream
        sizes[stream] = u32(data, 12)
    assert len(sizes) == 188 and sizes.keys() == ids.keys()

    users = defaultdict(list)
    holders = Counter()
    seen = Counter()
    for file in groups.rglob("*_simgroup_*.bin"):
        stream = file.parent.relative_to(groups).as_posix()
        city = "/".join(stream.split("/")[:2]) in {"gf2/miami", "gf2/cuba", "gf2/queens"}
        data = file.read_bytes()
        n, _, aux_size, str_size, table = struct.unpack_from("<5I", data, 0x18)
        objects = struct.unpack_from(f"<{n}I", data, table)
        strings = table + n * 4 + aux_size
        units, _ = packets(data, strings + str_size, objects[0] if n else len(data))
        for obj in objects:
            guid = rel(data, obj + 0x24)
            match = ids.get(stream) == data[guid:guid + 16]
            owner = u32(data, obj + 0x28)
            if match:
                holders[owner] += 1
            links, count = data[obj + 30:obj + 32]
            for i in range(links, links + count):
                key = rel(data, obj + 0x2C + 4 * i)
                cls, _, _, slots, indices = units[key]
                if cls == ZONE_WORLD:
                    word = u32(data, slots[indices.index(1)])
                    assert word == 0xFF800000, stream
                    seen["ZoneWorld.1"] += 1
                if cls != ZONE_LOD:
                    continue
                assert owner == ZONE_LOD
                seen["objects"] += 1
                if city:
                    seen["city objects"] += 1
                if 0 not in indices:
                    continue
                addr = rel(data, slots[indices.index(0)])
                assert strings <= addr < strings + str_size, stream
                token = data[addr:data.index(b"\0", addr, strings + str_size)]
                assert token.isdigit() and token == str(int(token)).encode(), (stream, token)
                assert match == (token == b"0"), (stream, token)
                users[stream].append(int(token))
                if match:
                    seen[f"matching ids at {int(token)}"] += 1

    assert users.keys() == sizes.keys()
    assert holders == {ZONE_LOD: len(sizes)}
    assert seen == {
        "objects": 3586,
        "city objects": 3309,
        "ZoneWorld.1": 2,
        "matching ids at 0": 188,
    }
    assert sum(sizes.values()) == 323 and max(sizes.values()) == 10
    for stream, size in sizes.items():
        assert sorted(users[stream]) == list(range(size)), (stream, size, users[stream])
    print("streams", len(sizes), "lists", sum(sizes.values()), "largest", max(sizes.values()))
    print("list indices", sorted(Counter(i for group in users.values() for i in group).items()))
    print("resource id matches by class", {f"{k:08x}": v for k, v in sorted(holders.items())})
    print("attributes", dict(sorted(seen.items())))


if __name__ == "__main__":
    check(*map(Path, sys.argv[1:]))
