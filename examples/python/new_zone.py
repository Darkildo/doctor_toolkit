#!/usr/bin/env python3
"""Make a new zone of a level: a stream with a model of your own on the ground.

    python new_zone.py GAME gf2/miami my_yard crate.glb \\
        --sample gf2/miami/local/bonita/high --at 120 4 -35

The stream `gf2/doctor/<name>` depends on the level; the model is imported
into it with a collision, an object that shows it is placed at the point, and
the world grid of the level loads the zone when the player comes near. All of
it is one undoable operation of the workspace; the game files are not written.
"""

import argparse
import sys

import doctor_toolkit as dt


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("game", help="game directory")
    parser.add_argument("level", help="stream of the level with the world grid (gf2/miami)")
    parser.add_argument("name", help="name of the zone")
    parser.add_argument("model", help="model file: .glb, .fbx, .obj, .usd")
    parser.add_argument("--sample", required=True, help="zone with an object to take as a sample")
    parser.add_argument("--at", type=float, nargs=3, required=True, metavar=("X", "Y", "Z"))
    parser.add_argument("--reach", type=float, default=60.0, help="metres around it to load at")
    parser.add_argument("--no-grid", action="store_true", help="do not touch the world grid")
    parser.add_argument("--workspace", help="workspace directory")
    args = parser.parse_args()

    ws = dt.Game(args.game).workspace(dir=args.workspace)
    zone = f"gf2/doctor/{args.name}"
    x, y, z = args.at
    # An object with a model of its own: its class and its model are the pattern.
    sample = next(o for o in ws.objects(args.sample) if o["model"] and o["position"])
    metamodel = next(
        r.key
        for r in dt.Game(args.game).resources("metamodel")
        if r.id == sample["model"]
    )
    with ws.batch(f"New zone {args.name}"):
        ws.add_stream(zone, args.level)
        model = ws.import_model(
            metamodel, args.model, new_name=args.name, stream=zone, collision="simple"
        )
        added = next(k for k in model["added"] if ":metamodel:" in k)
        group = ws.add_simgroup(zone)
        placed = ws.add_object(
            group, sample["object"], position=(x, y, z), model=dt.parse_key(added)["ids"][3]
        )
        if not args.no_grid:
            r = args.reach
            ws.add_grid_cell(args.level, zone, (x - r, y - r, z - r), (x + r, y + r, z + r))
    print(f"{zone}: {len(model['added'])} resource(s), object {placed['object']}")

    # What the new stream names and no stream loaded with it has.
    for problem in ws.check_refs([zone]):
        print(f"check: {problem['what']}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
