#!/usr/bin/env python3
"""Check §132 snapshots and the Entity probe's journal after check_object_state.py.

    python3 research/check_entity_parts.py SESSION GUID VARIANT [--heap] [--resume N]

VARIANT 0 is the §115 fixture, 1 adds a model, 2 and 3 include one component,
4 and 5 also have a message input. Use the same GUID for all copies.
For the message tests, save the two extra snapshots as after1.json and
after2.json and the CLI responses as run.txt. Prefix each command with
"target:DoctorPartHit" or "send:DoctorPartHit" on a separate line; write
the Python repr of (exit_code, stripped_output) on the following line.
"""
import argparse
import json
import re
from pathlib import Path

from check_object_state import events, objects, require


def parts(row, variant, damaged, ending):
    has_component = variant >= 2
    hp = "44fa0000" if variant == 3 else "42c80000"
    expected = dict(extra=200 if has_component else 0,
                    model=int(variant >= 1 and not ending),
                    bits=3 if variant >= 1 and not ending else 0,
                    desc=int(has_component and not ending),
                    tail=int(has_component and not ending))
    if not ending:
        expected.update(vt="00e35378" if variant >= 1 else "00000000",
                        parts=2 if variant >= 1 else 0,
                        need=200 if has_component else 0,
                        count=int(has_component), owner=int(has_component),
                        first="00d93518" if has_component else "00000000",
                        hp=hp if has_component and not damaged else "00000000",
                        max=hp if has_component else "00000000")
    for key, value in expected.items():
        require(row.get(key) == str(value), f"{key} expected {value} in {row}")


def check(folder, guid, variant, heap, resume, send_first):
    log = (folder / "doctor_platform.log").read_text()
    loads, cls = objects(folder, guid)
    seen, reports, writes = events(log, guid)
    require(cls == "0x38523fc3" and loads == seen == (2 if resume else 3), "instance count")
    for i in range(1, loads + 1):
        for state in ("loaded", "unloaded"):
            require((folder / f"{state}{i}.json").is_file(), "missing snapshot")
    damaged_cycle = None
    if resume:
        expected = [[resume, resume + 1], [resume + 1]]
    elif variant < 4:
        expected = [[17, 20], [17, 19], [19]]
    else:
        expected = [[17, 17, 17], [17, 17, 17], [17]]
        if variant == 5:
            damaged_cycle = 1 if send_first else 2
            expected[damaged_cycle - 1] = [17, 18, 18]
            expected[2] = [expected[1][-1]]
        run = (folder / "run.txt").read_text()
        received = re.findall(r"(send|target):DoctorPartHit\n\(0, '(.+?)'\)", run)
        order = ["send", "target"] if send_first else ["target", "send"]
        answers = {"send": "1 listener(s) (1)", "target": "the object does not listen to this message (0)"}
        require(received == [(op, answers[op] if variant == 5 else "nobody listens to this message (0)")
                             for op in order for _ in range(2)], f"delivery {received}")
        for i in (1, 2):
            snapshot = json.loads((folder / f"after{i}.json").read_bytes())
            require(not snapshot["partial"], "incomplete after snapshot")
            require(sum(o["guid"].lower() == guid for o in snapshot["objects"]) == 1,
                    "entity missing after message")
    require(reports == [n for group in expected for n in group], f"reports {reports}")
    require(writes and writes[-1] == (reports[-1], 1), f"stores {writes}")
    lines = re.findall(r"Parts (report|end) (.+)", log)
    require(len(lines) == len(reports) + loads, "missing or extra parts events")
    observed = re.findall(r"State report serial=(\d+) guid=[0-9a-f]+ value=(\d+)", log)
    require(observed == [(str(i), str(value)) for i, group in enumerate(expected, 1)
                         for value in group], "report serial or count")
    index = 0
    for i, group in enumerate(expected, 1):
        for j in range(len(group) + 1):
            ending = j == len(group)
            event, text = lines[index]
            index += 1
            row = dict(pair.split("=") for pair in text.split())
            require(event == ("end" if ending else "report") and int(row["serial"]) == i,
                    f"mismatched parts event {event} {row}")
            parts(row, variant, i == damaged_cycle and j > 0, ending)
    for event in ("begin", "end"):
        serials = re.findall(rf"State {event} serial=(\d+)", log)
        require(serials == [str(i + 1) for i in range(loads)], f"{event} {serials}")
    actual_heap = re.findall(r"Heap (\w+)", log)
    cycle = ["allocated", "freed"] + (["absent"] if variant >= 4 and not resume else [])
    require(actual_heap == (cycle * loads if heap else []), f"heap {actual_heap}")
    print(folder.name, "variant", variant, "loads", loads, "reports", reports,
          "freed", actual_heap.count("freed"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("session", type=Path)
    parser.add_argument("guid", type=lambda s: bytes.fromhex(s).hex())
    parser.add_argument("variant", type=int, choices=range(6))
    parser.add_argument("--heap", action="store_true")
    parser.add_argument("--resume", type=int, help="expected positive counter in the input file")
    parser.add_argument("--send-first", action="store_true", help="broadcast before targeted delivery")
    args = parser.parse_args()
    require(len(args.guid) == 32, "GUID length")
    require(args.resume is None or args.resume > 0, "expected positive counter")
    require(not args.send_first or (args.variant >= 4 and not args.resume), "not a message test")
    check(args.session, args.guid, args.variant, args.heap, args.resume, args.send_first)


if __name__ == "__main__":
    main()
