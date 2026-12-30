#!/usr/bin/env python3
"""Check save-related data in PC 1.0.789.0 without a profile or save files.

    doctor-toolkit logic-export --original --type simgroup -o DIR GAME
    EARS_GF2_DIR=GAME python3 research/save_survey.py DIR

Report direct references to iMsgFirstSuccessWith* handles and hashes, packet and object
counts for TopDonChallenge, region city hashes and the jobs' accept messages.
The executable scan looks for literal addresses only. It cannot rule out
indirect access through an array or other pointer.
"""

import argparse
import json
import struct
from collections import Counter
from pathlib import Path

from exe_dis import Exe
from message_catalog import sdbm_lower


def message_refs(exe):
    names = set()
    # The constructor registers each name with push name; push handle;
    # call 0x00408240. The second Merchant entry has its own handle.
    for va in range(0x6F8686, 0x6F8739):
        off = exe.off(va)
        if exe.d[off] != 0x68 or exe.d[off + 5] != 0x68:
            continue
        name = exe.cstr(exe.u32(va + 1))
        if not name or not name.startswith("iMsgFirstSuccessWith"):
            continue
        handle = exe.u32(va + 6)
        refs = [f"{addr:08X}" for kind, addr in exe.xref(handle) if kind == "imm/data"]
        print(name, f"{handle:08X}", *refs)
        names.add(name.lower())
    for name in sorted(names):
        value = sdbm_lower(name)
        print(name, f"hash {value:08X}", "exe matches", exe.d.count(struct.pack("<I", value)))
    return names


def survey(root, names):
    hashes = {sdbm_lower(name) for name in names}
    totals = Counter(first_success_names=0, first_success_hashes=0)
    cities = Counter()
    accepts = {}
    for path in sorted(root.rglob("*_simgroup_*.json")):
        data = json.loads(path.read_text(encoding="utf-8"))
        totals["groups"] += 1
        for obj in data["objects"]:
            totals["challenge_objects"] += obj["class"].lower() == "26805035"
            for packet in obj["packets"]:
                key = packet["class"].lower()
                totals["challenge_packets"] += key == "26805035"
                for attr in packet["attrs"]:
                    value = attr["value"]
                    if isinstance(value, str) and value.lower() in names:
                        totals["first_success_names"] += 1
                    if attr["type"] == "hash":
                        totals["hash_values"] += 1
                        totals["first_success_hashes"] += int(value, 16) in hashes
                    elif attr["type"] == "int":
                        totals["int_values"] += 1
                        totals["first_success_hashes"] += (value & 0xFFFFFFFF) in hashes
                    if key == "84bf4579" and attr["index"] == 1:
                        cities[value] += 1
                    if key == "c48a0e3e" and attr["index"] == 1:
                        accepts[obj["guid"]] = value
    if not totals["groups"]:
        raise SystemExit("no exported SimGroup files found")
    print("counts", dict(totals))
    print("region cities", dict(cities))
    print("job GUIDs", len(accepts))
    for guid, accept in sorted(accepts.items()):
        print(guid, accept)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("export", type=Path)
    args = parser.parse_args()
    survey(args.export, message_refs(Exe()))
