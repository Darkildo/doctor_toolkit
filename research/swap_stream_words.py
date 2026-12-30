"""Reproduce the third material swap word on PC 1.0.789.0.

Run doctor-toolkit dump GAME --type TYPE --output ROOT/TYPE for
materialswaplistresource and mnl, then python3 research/swap_stream_words.py ROOT.
"""
import argparse
from collections import Counter
from itertools import combinations
from pathlib import Path
import struct
from zlib import crc32

from resource_tables import files, u32


def stream_name(path):
    package, city, *rest = path.parts
    return "_".join([package, city, "streams", city, *rest]).lower().encode("ascii")


def word(name):
    """Empirical CRC adjustment for the observed length range, not an engine routine."""
    if not 41 <= len(name) <= 93:
        raise ValueError(f"unverified name length {len(name)}")
    diff = 0xF66D5392
    for _ in range(41, len(name)):
        diff = crc32(b"\0", diff) ^ 0x7DC1556B
    return crc32(name + bytes(12)) ^ diff


def audit(root):
    mnl = files(root, "mnl", 1)[0].read_bytes()
    keys = set(struct.unpack_from(f"<{struct.unpack_from('<H', mnl, 2)[0]}I", mnl, 12))
    records = {}
    total = 0
    tag = "materialswaplistresource"
    for path in files(root, tag, 188):
        data = path.read_bytes()
        name = stream_name(path.parent.relative_to(root / tag))
        values = set()
        for start in struct.unpack_from(f"<{u32(data, 12)}I", data, 16):
            size = u32(data, start)
            total += size
            values.update(u32(data, start + 12 + i * 12) for i in range(size))
        assert len(values) == 1 and name not in records
        records[name], = values
    assert total == 6531 and len(set(records.values())) == 188
    assert not set(records.values()) & keys

    # Compare equal-length inputs before fitting the two constants.
    groups = Counter(map(len, records))
    same = [(a, b) for a, b in combinations(records, 2) if len(a) == len(b)]
    matched = [n for n in range(128) if all(
        crc32(a + bytes(n)) ^ crc32(b + bytes(n)) == records[a] ^ records[b]
        for a, b in same
    )]
    print(f"{len(groups)} lengths, {len(same)} pairs, common tail lengths {matched}")
    assert matched == [12]
    assert all(records[name] != crc32(name + bytes(12)) for name in records)
    first = b"gf2_cuba_streams_cuba_local_van_low_zone1"
    next_name = b"gf2_cuba_streams_cuba_local_yuri_low_zone1"
    a = records[first] ^ crc32(first + bytes(12))
    b = records[next_name] ^ crc32(next_name + bytes(12))
    print(f"initial {a:08x}, step {b ^ crc32(bytes(1), a):08x}")
    assert (a, b ^ crc32(bytes(1), a)) == (0xF66D5392, 0x7DC1556B)
    for name, actual in records.items():
        assert word(name) == actual, name
    print(f"matched {len(records)} streams ({len(records)-2} beyond calibration), {total} swaps")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    audit(parser.parse_args().root)
