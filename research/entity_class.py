#!/usr/bin/env python3
"""Give Entity objects of an extracted SimGroup the class of a native mod.

python3 research/entity_class.py SOURCE TARGET CLASS OBJECT [OBJECT...]

Only the class hash of each named object changes: the packets, the matrix
and the GUID stay those of Entity (docs/analysis/game-bench.md section 148).
Put the result back with `doctor-toolkit replace`. Prints the GUIDs.
"""

import argparse
import struct
from pathlib import Path


def sdbm(name):
    value = 0
    for c in name.lower().encode():
        value = (c + (value << 6) + (value << 16) - value) & 0xFFFFFFFF
    return value


# The class of the game and the ones of our own test mods.
ENTITY = {sdbm(name) for name in ("Entity", "DoctorBenchEntity", "DoctorMarker")}


def give_class(data, name, objects):
    data = bytearray(data)
    if data[8:16] != b"GmiS\x01\0\0\0":
        raise ValueError("expected a SimGroup")
    count, _, _, _, table = struct.unpack_from("<5I", data, 0x18)
    guids = []
    for index in objects:
        if not 0 <= index < count:
            raise ValueError(f"no object {index} of {count}")
        at = struct.unpack_from("<I", data, table + 4 * index)[0]
        if struct.unpack_from("<I", data, at + 0x28)[0] not in ENTITY:
            raise ValueError(f"object {index} is not an Entity")
        struct.pack_into("<I", data, at + 0x28, sdbm(name))
        guid = at + 0x24 + struct.unpack_from("<i", data, at + 0x24)[0]
        guids.append(data[guid:guid + 16].hex())
    return bytes(data), guids


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("target", type=Path)
    parser.add_argument("name")
    parser.add_argument("object", type=int, nargs="+")
    args = parser.parse_args()
    data, guids = give_class(args.source.read_bytes(), args.name, args.object)
    with args.target.open("xb") as f:
        f.write(data)
    print("\n".join(guids))


if __name__ == "__main__":
    main()
