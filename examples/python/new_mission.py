#!/usr/bin/env python3
"""Make a mission from a description in JSON, check it, build a mod.

    python new_mission.py --example > quest.json
    python new_mission.py GAME quest.json --mod quest.zip

The description is a dict `doctor_toolkit.params.MissionSpec`; the check plays
the logic of the mission without the game. The mission is one undoable
operation of the workspace; the game files are not written.
"""

import argparse
import json
import sys
from pathlib import Path

import doctor_toolkit as dt


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("game", nargs="?", help="game directory")
    parser.add_argument("mission", nargs="?", help="description of the mission (JSON)")
    parser.add_argument("--example", action="store_true", help="print a description to start from")
    parser.add_argument("--workspace", help="workspace directory")
    parser.add_argument("--mod", help="build this mod file from the workspace")
    args = parser.parse_args()
    if args.example:
        print(json.dumps(dt.mission_example(), indent=2, ensure_ascii=False))
        return 0
    if not args.mission:
        parser.error("give the game directory and the description")

    mission = json.loads(Path(args.mission).read_text(encoding="utf-8"))
    ws = dt.Game(args.game).workspace(dir=args.workspace)
    made = ws.create_mission(mission)
    for finding in made["findings"]:
        print(f"{finding['severity']}: {finding['text']}", file=sys.stderr)
    report = ws.check_mission(mission["id"])
    print(f"{mission['id']}: {'playable' if report['playable'] else 'NOT playable'}")
    if not report["playable"]:
        ws.undo()
        return 1
    if args.mod:
        built = ws.build_mod(args.mod, mission["id"])
        print(f"{args.mod}: {built['resources'] + built['added']} resource(s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
