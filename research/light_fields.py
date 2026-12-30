"""Cross-check EARSLight T3 command names, switch and lighttoc (PC 1.0.789.0).

Use doctor-toolkit dump GAME --type TYPE --output ROOT/TYPE for metamodel and lighttoc,
then EARS_GF2_DIR=GAME python3 research/light_fields.py ROOT.
"""
import argparse
from collections import Counter
import math
from pathlib import Path
import struct

from exe_dis import Exe
from resource_tables import files, u32


def commands(root):
    counts = Counter()
    types = (b"EARSLight", b"EARSBoxLight")
    for path in files(root, "metamodel", 12315):
        data = path.read_bytes()
        if not any(t in data for t in types):
            continue
        base = u32(data, 0x40)
        n, = struct.unpack_from("<H", data, 0x5E)
        for i in range(n):
            name, cls, index = struct.unpack_from("<3I", data, base + i * 24 + 4)
            owner = data[cls:data.index(0, cls)]
            if owner in types:
                counts[owner.decode(), index, data[name:data.index(0, name)].decode()] += 1
    assert len(counts) == 20
    assert {i for t, i, _ in counts if t == 'EARSLight'} == set(range(18))
    assert {i for t, i, _ in counts if t == 'EARSBoxLight'} == {0, 2}
    return counts


def audit(root):
    exe = Exe()
    for (cls, index, name), count in sorted(commands(root).items()):
        entry = exe.u32(0x44E38C + 4 * index) if cls == 'EARSLight' else (0x44E4FC, None, 0x44E461)[index]
        print(f"{cls}.{index} {name} rows={count} case={entry:08x}")
    angle_types = {i for i in range(16) if exe.d[exe.off(0xE35658) + i]}
    factor, = struct.unpack_from("<f", exe.d, exe.off(0xE445C8))
    assert math.isclose(factor, math.pi / 180, rel_tol=1e-7)
    assert struct.unpack_from("<f", exe.d, exe.off(0xE44584)) == (255.0,)
    print("radians", sorted(angle_types))
    rows = []
    for path in files(root, "lighttoc", 30):
        data = path.read_bytes()
        a, b, n, m = struct.unpack_from("<IIHH", data, 4)
        for offset, size, count in [(a, 160, n), (b, 304, m)]:
            for i in range(count):
                at = offset + size * i
                row = data[at:at + size]
                assert len(row) == size and row[0x120:] == bytes(16 if size == 304 else 0)
                rows.append(row)
    assert len(rows) == 402
    bias_zero = [r[0x84:0xA0].split(b"\0", 1)[0] for r in rows if not u32(r, 0x7C)]
    assert bias_zero == [b"directional_key"]
    assert {struct.unpack_from("<f", r, 0x68)[0] for r in rows} == {0, 0.25, 1}
    print("no angle conversion", Counter(row[0x54] for row in rows if row[0x54] not in angle_types))
    for at in [0x50, 0x58, 0x80]:
        print(hex(at), Counter(hex(u32(row, at)) for row in rows))
    for at in range(0x60, 0x80, 4):
        values = Counter(struct.unpack_from('<f', row, at)[0] for row in rows)
        print(f"{at:02x} min={min(values):.6g} max={max(values):.6g} distinct={len(values)}")
    for mask in [0xC003, 0xC, 0x60, 0x10, 0x80]:
        print(hex(mask), Counter(hex(struct.unpack_from('<H', row, 0x56)[0] & mask) for row in rows))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('root', type=Path)
    audit(parser.parse_args().root)
