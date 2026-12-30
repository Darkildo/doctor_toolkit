#!/usr/bin/env python3
"""Check an object counter in an isolated PC test session (game-bench §117.3).

    python3 research/check_object_state.py SESSION GUID [--tool doctor-toolkit]

SESSION contains doctor_platform.log, snapshots of live objects in
initial.json, loaded1.json, ... and one saved/GF2-EN-autosave (subdirectories
allowed). For a menu load, --source points to the exact input save file.
Supply the test object's 16-byte GUID as 32 hex digits.
"""

import argparse
import json
import re
import subprocess
from pathlib import Path


def require(ok, label):
    if not ok:
        raise ValueError(label)


def counter(tool, path, guid):
    text = subprocess.check_output(
        [tool, "save", str(path), "--chunk", "object-state", "--json"]
    )
    save = json.loads(text)
    for name, check in save["checksums"].items():
        require(check["stored"] == check["computed"], f"checksum {name}")
    records = save["content"]["object-state"]["object-state"]
    own = [r for r in records if r["kind"].lower() == "d0c71703"]
    if not own:
        return None
    require(len(own) == 1, "duplicate counter")
    record = own[0]
    require(record["guid"].lower() == guid and record["sub_key"] == -1, "wrong key")
    data = bytes.fromhex(record["data"])
    require(len(data) == 4 and record["flags"] & 1, "size or flags")
    return int.from_bytes(data, "little")


def objects(folder, guid):
    snapshots = sorted(folder.glob("loaded*.json"))
    require(snapshots, "missing snapshots")
    classes = set()
    for path in [folder / "initial.json", *snapshots, *folder.glob("unloaded*.json")]:
        world = json.loads(path.read_bytes())
        require(not world["partial"], f"{path}: partial object list")
        matches = [o for o in world["objects"] if o["guid"].lower() == guid]
        require(len(matches) == int(path.name.startswith("loaded")), f"{path}: {len(matches)}")
        for obj in matches:
            cls = obj["class_hash"]
            if cls == "0x38523fc3":
                require(obj["class"] == "Entity" and obj["position"] == [117.5, 2.25, 351.125],
                        "unexpected Entity position or class")
            else:
                require(cls == "0x00000000" and obj["position"] is None, "unexpected Base")
            classes.add(cls)
    require(len(classes) == 1, "class changed across loads")
    return len(snapshots), classes.pop()


def events(log, guid):
    for error in ("missing store", "wrong record", "allocation failed", "unexpected object"):
        require("State " + error not in log, error)
    rows = re.findall(
        r"State (\w+) serial=(\d+) guid=([a-f0-9]+) value=(\d+) found=([01]) flags=(\d+) category=(\d+)",
        log,
    )
    current = None
    reports = []
    writes = []
    seen = 0
    for event, serial, key, value, found, flags, category in rows:
        number = int(value)
        require(key == guid, "GUID in DLL log")
        if event == "begin":
            seen += 1
            require(current is None and number == 17, "bad initial value or missing destruction")
            current = number
        require(int(serial) == seen and current is not None, "unexpected instance")
        if event in ("lookup", "restore"):
            if found == "0":
                require(number == 17, "missing record should reset the counter")
            current = number
        elif event == "bump":
            current += 1
        elif event == "report":
            reports.append(number)
        elif event == "store":
            require(found == "1" and category == "1", "state store category")
            writes.append((number, int(flags) & 1))
        require(current == number, f"{event}: expected {current}, got {number}")
        if event == "end":
            current = None
    return seen, reports, writes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("session", type=Path)
    parser.add_argument("guid", type=lambda s: bytes.fromhex(s).hex())
    parser.add_argument("--tool", default="doctor-toolkit")
    parser.add_argument("--source", type=Path, help="input file used to resume the game")
    parser.add_argument("--expect", help="expected number or 'absent'")
    parser.add_argument("--reports", help="expected reports separated by commas")
    args = parser.parse_args()
    require(len(args.guid) == 32, "GUID length")
    folder = args.session
    saved, = (folder / "saved").rglob("GF2-EN-autosave")
    result = counter(args.tool, saved, args.guid)
    log = (folder / "doctor_platform.log").read_text()
    loads, cls = objects(folder, args.guid)
    seen, reports, writes = events(log, args.guid)
    if "State registering Base" in log:
        require(cls == "0x00000000" and "classes +1" in log, "SDK Base registration")
        require(seen == loads, "Base creation and load counts differ")
    elif "State registering Entity" in log:
        require(cls == "0x38523fc3" and "classes +0" in log, "delegated Entity registration")
        require(seen == loads, "Entity creation and load counts differ")
    else:
        require(not seen and "no native mods" in log, "no-mod control")
    if seen:
        require(writes, "mod did not receive a store event")
    if args.source:
        before = counter(args.tool, args.source, args.guid)
        require(args.source.read_bytes() != saved.read_bytes(), "input reused as output")
        if seen:
            require(0 <= log.find("State restore absent") < log.find("State begin"),
                    "expected restoration before loading this zone")
            initial = 17 if before is None else before
            require(reports and reports[0] == initial, f"input {initial}, reports {reports}")
            lookup = f"State lookup serial=1 guid={args.guid} value={initial} found={int(before is not None)}"
            require(lookup in log, "first lookup differs from input")
        else:
            require(before == result, "counter changed without the mod")
    if args.expect is not None:
        expected = None if args.expect == "absent" else int(args.expect)
        require(result == expected, f"expected {expected}, got {result}")
    if args.reports is not None:
        expected = [int(x) for x in args.reports.split(",") if x]
        require(reports == expected, f"expected {expected}, got {reports}")
    if writes:
        value, flag = writes[-1]
        require(result == (value if flag else None), "file differs from last store")
    print(folder.name, cls, "loads", loads, "instances", seen,
          "reports", reports, "stores", writes, "file", result)


if __name__ == "__main__":
    main()
