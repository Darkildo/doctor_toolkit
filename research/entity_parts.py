#!/usr/bin/env python3
"""Build the exact SimGroup variants for game-bench section 132.

Input is the DoctorBenchEntity payload from check_entity.py prepare (§115).
Only the 552-byte fixture is supported. The generated object GUID may vary.
Writes new files only.
"""
import argparse
import hashlib
from pathlib import Path
from struct import pack, pack_into, unpack_from


def variants(data):
    # simgroup-add generates a fresh key. Check everything except the first
    # eight bytes of the new GUID, retaining the toolkit's machine identifier.
    normalized = data[:0xac] + bytes(8) + data[0xb4:]
    if hashlib.sha256(normalized).hexdigest() != (
        "108ee66c5e5b97b53c372fd5ce3c4df7e5d15c279975ca453cc5586522dd925f"
    ):
        raise ValueError("expected the section 115 DoctorBenchEntity fixture")
    yield data
    # Reuse the donor's Entity packet at 0x128. Replace the now-unused
    # zero Entity packet at 0x168 and move the three object records as a unit.
    for initial in (None, 100, 2000):
        packets = b""
        if initial is not None:
            # One stock component. Only CMD_SetInitialHealth is nonzero.
            packets = pack("<IHHI", 0x9F3FA445, 1, 0, 0xDC51EBB1)
            packets += pack("<IHHf", 0xDC51EBB1, 8, 0xfe, initial)
        out = bytearray(data[:0x168] + packets + data[0x170:])
        delta = len(packets) - 8
        for i in range(3):
            loc = 0x30 + i * 4
            obj = unpack_from("<I", data, loc)[0] + delta
            pack_into("<I", out, loc, obj)
            # All three records lack links and component lists at this point.
            for off in [0x24, *range(0x2c, 0x2c + 4 * out[obj + 0x1f], 4)]:
                rel = unpack_from("<i", out, obj + off)[0]
                pack_into("<i", out, obj + off, rel - delta)
        pack_into("<i", out, obj + 0x38, 0x128 - (obj + 0x38))
        if initial is not None:
            out[obj + 0x1c] |= 8
            out[obj + 0x1f] += 1
            pack_into("<i", out, obj + 0x20, 0x168 - (obj + 0x20))
            out.extend(pack("<i", 0x174 - len(out)))
        yield bytes(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    for i, variant in enumerate(variants(args.fixture.read_bytes())):
        with (args.output / f"variant{i}.bin").open("xb") as f:
            f.write(variant)


if __name__ == "__main__":
    main()
