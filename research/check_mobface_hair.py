#!/usr/bin/env python3
"""Compare the two Hair menu runs in game-bench §117.4 (PC 1.0.789.0).

    python3 research/check_mobface_hair.py CONTROL EDITED [--tool doctor-toolkit]

Each run has before/ and after/ with one copied GF2-EN-autosave in each
tree. No profiles, screenshots or game files are needed.
"""

import argparse
import json
import struct
import subprocess
from pathlib import Path


def require(ok, label):
    if not ok:
        raise ValueError(label)


def read(tool, folder):
    path, = folder.rglob("GF2-EN-autosave")
    text = subprocess.check_output([tool, "save", str(path), "--chunk", "mobface", "--json"])
    save = json.loads(text)
    for name, check in save["checksums"].items():
        require(check["computed"] == check["stored"], f"{folder}: {name} checksum")
    block = save["content"]["mobface"]
    face = block["mobface"]
    looks = face["looks"]
    require(face["layout"] == 17, "unexpected menu version")
    require(len(looks) == 8 and all(len(slot) == 164 for slot in looks), "look sizes")
    require(not any(any(slot) for slot in looks[1:]), "crew changed")
    raw = bytes.fromhex(block["hex"])
    expected = struct.pack("<III", 17, face["edited_faces"], face["edited_clothes"])
    expected += b"".join(struct.pack("<164I", *slot) for slot in looks)
    require(expected == raw, "decoded values differ from bytes")
    return raw


def check_run(tool, folder, choice):
    before = read(tool, folder / "before")
    after = read(tool, folder / "after")
    require(before == struct.pack("<I", 17) + bytes(5256), "expected an untouched player")
    require(struct.unpack_from("<III", after) == (17, 1, 0), "appearance masks")
    require(struct.unpack_from("<I", after, 0x28)[0] == choice, "hair style")
    count = sum(x != 0 for x in struct.unpack_from("<164I", after, 12))
    print(folder.name, "player nonzero words", count, "style", choice)
    return after


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("control", type=Path)
    parser.add_argument("edited", type=Path)
    parser.add_argument("--tool", default="doctor-toolkit")
    args = parser.parse_args()
    control = check_run(args.tool, args.control, 0)
    edited = check_run(args.tool, args.edited, 1)
    changes = [i for i, (a, b) in enumerate(zip(control, edited)) if a != b]
    require(changes == [0x28], f"unexpected byte differences: {changes}")
    print("only changed byte: mobface +0x28, 0 -> 1")


if __name__ == "__main__":
    main()
