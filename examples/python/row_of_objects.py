#!/usr/bin/env python3
"""Copy an object of a level into a row, standing on the ground.

    python row_of_objects.py GAME gf2/miami/local/bonita/high --filter Destructible
    python row_of_objects.py GAME gf2/miami/local/bonita/high --filter Crate \\
        --count 5 --step 1.5 0 0 --mod crates.zip

Without `--count` the objects are only listed. The copies are one undoable
operation of the workspace; the game files are not written. `--mod` checks the
changes and builds a mod of them.
"""

import argparse
import sys

import doctor_toolkit as dt


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("game", help="game directory")
    parser.add_argument("stream", help="zone of the level")
    parser.add_argument("--filter", help="part of the class or the name of the object")
    parser.add_argument("--count", type=int, default=0, help="number of copies")
    parser.add_argument(
        "--step", type=float, nargs=3, default=(1.5, 0.0, 0.0), metavar=("X", "Y", "Z")
    )
    parser.add_argument("--in-air", action="store_true", help="do not put them on the ground")
    parser.add_argument("--workspace", help="workspace directory")
    parser.add_argument("--mod", help="build this mod file from the workspace")
    args = parser.parse_args()

    ws = dt.Game(args.game).workspace(dir=args.workspace)
    found = [o for o in ws.objects(args.stream, filter=args.filter) if o["position"]]
    for o in found[:20]:
        x, y, z = o["position"]
        print(f"{o['object']}  {o['class_name']}  {o['name'] or '-'}  ({x:.2f}, {y:.2f}, {z:.2f})")
    if not found or not args.count:
        print(f"{len(found)} object(s)")
        return 0 if found else 1

    first = found[0]["object"]
    copies = []
    with ws.batch(f"A row of {args.count}"):
        for i in range(1, args.count + 1):
            copies += ws.duplicate_objects(first, offset=[i * step for step in args.step])
        # The height where there is no ground stays; none at all is an error.
        if not args.in_air:
            ws.move_objects(copies, on_ground=True)
    for name in copies:
        print(f"{name}: {ws.object(name)['position']}")

    report = ws.validate()
    for problem in report["errors"] + report["warnings"]:
        print(f"check: {problem['what']}", file=sys.stderr)
    if args.mod and report["ok"]:
        built = ws.build_mod(args.mod, "A row of objects")
        print(f"{args.mod}: {built['resources']} resource(s)")
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
