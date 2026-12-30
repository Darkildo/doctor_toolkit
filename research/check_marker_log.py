#!/usr/bin/env python3
"""Check the life of DoctorMarker objects in doctor_platform.log.

python3 research/check_marker_log.py LOG [LOG...] [--save FILE --tool CLI]

For every log (docs/analysis/game-bench.md section 148): each object is
created once and deleted once under one serial, by the listener entry; the
count of objects alive is right in every line; a hit reaches each marker
once for a broadcast and one marker for send_to; an object made again starts
with the hits its GUID had; the listeners the bus keeps equal the objects
alive. Prints who deleted how many. --save compares the saved counters.
"""

import argparse
import json
import re
import subprocess
from collections import Counter
from pathlib import Path

LINE = re.compile(
    r"\[\s*([\d.]+)\] mod: Marker (\S+) serial=(\d+) object=(\w+) guid=(\w+) "
    r"hits=(\d+) alive=(\d+) detail=(\w+)")
PROBE = re.compile(r"\[\s*([\d.]+)\] mod: Probe refs alive=(\d+) dead=(\d+) "
                   r"listeners hit=(\d+) list=(\d+) objects=(\d+)")
WHO = {0x00445D91: "stream", 0x00447E15: "by GUID", 0x00447F36: "all but persistent",
       0x00448067: "all objects", 0x00408876: "delete list"}


def require(ok, label):
    if not ok:
        raise ValueError(label)


def check(path, leak, menu):
    alive, hits, places = {}, {}, {}
    deleted, direct, broadcast, made, probes, back = Counter(), 0, 0, 0, 0, 0
    for line in path.read_text().splitlines():
        if m := PROBE.search(line):
            probes += 1
            require(int(m[4]) == int(m[5]), f"{path}: {line}")
            require((int(m[4]) == len(alive)) or leak, f"{path}: listeners: {line}")
        m = LINE.search(line)
        if not m:
            continue
        event, serial, place, guid = m[2], int(m[3]), m[4], m[5]
        count, detail = int(m[6]), int(m[8], 16)
        if event == "created":
            require(serial not in alive and place not in {a[0] for a in alive.values()},
                    f"{path}: {line}")
            alive[serial] = (place, guid)
            made += 1
            places.setdefault(guid, []).append(place)
        else:
            require(alive[serial] == (place, guid), f"{path}: {line}")
        if event == "hit":
            require(count == hits.get(guid, 0) + 1, f"{path}: {line}")
            hits[guid] = count
            broadcast += detail == 1
            direct += detail == 0
        elif event in ("ready", "state"):
            if event == "ready" and menu and count < hits.get(guid, 0):
                hits[guid] = count
                back += 1
            hits.setdefault(guid, count)
            require(count == hits[guid], f"{path}: state lost: {line}")
        elif event.startswith("deleted"):
            require(event == "deleted+3c", f"{path}: another entry: {line}")
            del alive[serial]
            deleted[WHO.get(detail, f"{detail:08x}")] += 1
        require(int(m[7]) == len(alive), f"{path}: alive: {line}")
    again = sum(len(p) - 1 for p in places.values())
    same = sum(a == b for p in places.values() for a, b in zip(p, p[1:]))
    print(f"{path.parent.name}: made {made}, deleted {dict(deleted)}, left {len(alive)}, "
          f"hits by broadcast {broadcast}, direct {direct}, "
          f"made again {again}, at the same address {same}, probe lines {probes}"
          + (f", counts back to the save {back}" if menu else ""))
    return hits


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path, nargs="+")
    parser.add_argument("--save", type=Path)
    parser.add_argument("--tool", default="doctor-toolkit")
    parser.add_argument("--leak", action="store_true",
                        help="the build with LEAK=1: listeners may stay")
    parser.add_argument("--menu", action="store_true",
                        help="the run left for the menu: unsaved hits are gone")
    args = parser.parse_args()
    for path in args.log:
        hits = check(path, args.leak, args.menu)
    if args.save:
        text = subprocess.check_output(
            [args.tool, "save", str(args.save), "--chunk", "object-state", "--json"])
        saved = {r["guid"].lower(): int.from_bytes(bytes.fromhex(r["data"]), "little")
                 for r in json.loads(text)["content"]["object-state"]["object-state"]
                 if r["kind"].lower() == "d0c71748"}
        require(saved == {g: n for g, n in hits.items() if n}, f"saved {saved}, log {hits}")
        print(f"save: {len(saved)} counters, the same")


if __name__ == "__main__":
    main()
