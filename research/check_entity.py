#!/usr/bin/env python3
"""Prepare and check the two Entity runs in docs/analysis/game-bench.md §115.

"prepare" takes the extracted SimGroup with an Entity added as object 2 and
writes a new payload with just its class hash changed. "check" takes the
directory containing the two raw extractions and the two session folders.
"""

import argparse
import json
import re
import struct
from pathlib import Path


def require(condition, label):
    if not condition:
        raise ValueError(label)


def payload(source):
    data = bytearray(source.read_bytes())
    # Header and object of PC 1.0.789.0, docs/formats/simgroup.md §1, §3.
    require(data[8:16] == b"GmiS\x01\0\0\0", "expected a SimGroup")
    require(struct.unpack_from("<I", data, 0x18)[0] == 3, "expected three objects")
    pos = struct.unpack_from("<I", data, 0x38)[0]
    require(struct.unpack_from("<I", data, pos + 0x28)[0] == 0x38523FC3, "expected Entity")
    struct.pack_into("<I", data, pos + 0x28, 0x3CF20ED4)  # DoctorBenchEntity
    guid = pos + 0x24 + struct.unpack_from("<i", data, pos + 0x24)[0]
    require(0 <= guid <= len(data) - 16, "bad GUID pointer")
    return data, data[guid:guid + 16].hex()


def check_session(folder, guid, originals, mod):
    for step in ("initial", "loaded1", "unloaded1", "loaded2", "unloaded2"):
        world = json.loads((folder / f"{step}.json").read_text())
        require(not world["partial"], f"{folder}/{step}: partial object list")
        matches = [o for o in world["objects"] if o["guid"].lower() == guid]
        require(len(matches) == int(step.startswith("loaded")), f"{folder}/{step}: {matches}")
        for obj in originals:
            n = sum(o["guid"].lower() == obj["guid"] for o in world["objects"])
            require(n == len(matches), f"{folder}/{step}: original {obj['guid']}")
        if matches:
            require(matches[0]["class"] == "Entity", f"{step}: unexpected in-game class")
            require(matches[0]["position"] == [117.5, 2.25, 351.125], f"{step}: wrong position")
    log = (folder / "doctor_platform.log").read_text()
    require(log.count("DoctorBenchEntity registered") == 1, "registration")
    events = re.findall(r"DoctorBenchEntity (created|deleting)=(\d+) (?:object|listener)=([\da-fA-F]+)", log)
    expected = [("created", "1"), ("deleting", "1"), ("created", "2"), ("deleting", "2")]
    require([(e, n) for e, n, _ in events] == (expected if mod else []), f"events: {events}")
    for creation, deletion in zip(events[::2], events[1::2]):
        require(int(creation[2], 16) + 0x3C == int(deletion[2], 16), "wrong listener")
    print(f"{folder.name}: OK")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    prepare = commands.add_parser("prepare")
    prepare.add_argument("source", type=Path)
    prepare.add_argument("target", type=Path)
    commands.add_parser("check").add_argument("out", type=Path)
    args = parser.parse_args()
    if args.action == "prepare":
        data, guid = payload(args.source)
        with args.target.open("xb") as target:
            target.write(data)
        print(guid)
        return
    filename = "00054_simgroup_00000000.bin"
    data, guid = payload(args.out / "raw0" / filename)
    require(data == (args.out / "raw1" / filename).read_bytes(), "unexpected SimGroup diff")

    def objects(folder):
        path, = (args.out / folder).rglob("00054_simgroup_00000000.json")
        return json.loads(path.read_text())["objects"]

    originals = objects("exp")
    require(len(originals) == 2, "wrong base zone")
    for i in (0, 1):
        variant = objects(f"exp{i}")
        require(variant[:2] == originals and variant[2]["guid"] == guid, f"exp{i}: object diff")
        check_session(args.out / f"out-game/entity{i}", guid, originals, bool(i))


if __name__ == "__main__":
    main()
