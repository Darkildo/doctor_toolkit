"""Reproduce the Queens airport high-detail budget, game-bench §130.

Use the stock grid (world-grid info GAME gf2/queens --json > grids.json).
The game's files supply the actual weights. Optional --extra models a change
to terrain_13 on top of them. Accepts the text output of live streams.
Only the initial spawn is modelled: stationary player, no prior requests,
no missions, interiors, modded children or changes to the grid or budgets.
"""
import argparse
from collections import Counter
import json
import math
from pathlib import Path

from wgi_survey import load_tocs

SPAWN = (-514.512, 6.615, -248.014)
HIGH = "gf2\\queens\\local\\genna\\high\\"
LIMIT = 25 * 1024 * 1024


def predict(grid, toc, extra):
    candidates = []
    for cell in grid["cells"]:
        if cell["kind"] != 0:
            continue
        name, size, _, _ = toc[int(cell["stream_hash"], 16)]
        if name == HIGH + "terrain_13":
            size += extra
        distance = math.dist(SPAWN, cell["centre"])
        priority = 500 if cell["flags"] & 1 else (1 - distance / 200) * 100
        if priority >= 10:
            candidates.append((priority, name, size))

    chosen, used = [], 0
    for priority, name, size in sorted(candidates, reverse=True):
        if used + size > LIMIT or len(chosen) == 64:
            print("stop", name, "bytes over budget", used + size - LIMIT)
            break
        chosen.append(name + ".str")
        used += size
        print(f"{priority:7.3f} {name:55} {size:8} {used:8}")
    print("cells", len(chosen), "bytes", used, "limit", LIMIT)
    return chosen


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("game")
    parser.add_argument("grids", type=Path)
    parser.add_argument("--extra", type=int, default=0, help="additional bytes")
    parser.add_argument("--streams", nargs="+", type=Path)
    args = parser.parse_args()
    grid = json.loads(args.grids.read_text(encoding="utf-8"))[0]["grid"]
    if len(grid["cells"]) != 260 or args.extra < 0:
        parser.error("expected stock Queens and non-negative extra weight")
    # Equal-priority cells may swap places. Count each name including the
    # always-present sky and ocean, ignoring streams of other partitions.
    expected = Counter(predict(grid, load_tocs(args.game), args.extra))
    for streams in args.streams or []:
        loaded = streams.read_text(encoding="utf-8").splitlines()
        actual = Counter(s for s in loaded if s in expected or "\\high\\" in s)
        missing = sorted((expected - actual).elements())
        extra = sorted((actual - expected).elements())
        if missing or extra:
            raise SystemExit(f"{streams.name}: missing {missing}, extra {extra}")
        print(streams.name, "names and multiplicities match (order ignored)")


if __name__ == "__main__":
    main()
