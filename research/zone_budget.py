"""What the world grid can load at a point, and what extra weight costs (docs/analysis/game-bench.md §157).

    doctor-toolkit world-grid info GAME gf2/queens --json > grid.json
    python3 research/zone_budget.py GAME grid.json at -- X,Y,Z [X,Y,Z ...]
    python3 research/zone_budget.py GAME grid.json --add STREAM=MIB [--mb 25,20,8] [--names] at -- X,Y,Z
    python3 research/zone_budget.py GAME grid.json reach
    python3 research/zone_budget.py GAME grid.json check SAMPLES.jsonl

`at` lists for the high, medium and low partitions how many streams fit and
the weight of those the distance alone would allow. `reach` walks a 25 m net
over the zones and prints how far detail reaches when the nearest zone gets
heavier. `check` compares the prediction with samples of a game: lines of
JSON with `pos` and `streams` (the output of `live streams`).
Rule (0x0088BB70): cells by falling priority, until one does not fit. A
stream already loaded gets 5 points more: `check` carries that over from one
sample to the next, `at` and `reach` take a player who just appeared. A
standing player; cells of missions and interiors (kind other than 0) and
child streams are left out.
"""
import argparse
import json
import math
import statistics

from wgi_survey import load_tocs

PARTITIONS = (("high", 200, 25), ("medium", 500, 20), ("low", 2000, 8))
MIB = 1 << 20


def cells(grid, toc):
    out = []
    for cell in grid["cells"]:
        entry = toc.get(int(cell["stream_hash"], 16))
        if cell["kind"] == 0 and entry:
            out.append((cell["centre"][:3], bool(cell["flags"] & 1), entry[0], entry[1]))
    return out


def pick(items, point, radius, limit, extra=None, loaded=()):
    """(streams that load, their weight, weight of all in reach, distance of the first that does not fit)"""
    wanted = []
    for centre, always, name, size in items:
        distance = math.dist(point, centre)
        priority = (500 if always else (1 - distance / radius) * 100) + 5 * (name.lower() in loaded)
        if priority >= 10:
            wanted.append((priority, name, size + (extra or {}).get(name, 0), distance))
    wanted.sort(reverse=True)
    names, used, cut = [], 0, None
    for _, name, size, distance in wanted:
        if used + size > limit or len(names) == 64:
            cut = distance
            break
        names.append(name)
        used += size
    return names, used, sum(w[2] for w in wanted), cut


def reach(items, radius, budget):
    ground = [(c, size) for c, always, _, size in items if not always]
    xs, zs = [c[0] for c, _ in ground], [c[2] for c, _ in ground]
    points = []
    for x in range(int(min(xs)), int(max(xs)), 25):
        for z in range(int(min(zs)), int(max(zs)), 25):
            distance, y = min((math.hypot(x - c[0], z - c[2]), c[1]) for c, _ in ground)
            if distance < 60:
                points.append((x, min(y, 12), z))
    print(f"  {len(points)} points, {len(ground)} zones")
    for extra in (0, 1, 2, 3, 5, 8):
        distances = []
        for p in points:
            near = min(items, key=lambda i: (i[1], math.dist(p, i[0])))[2]
            cut = pick(items, p, radius, budget * MIB, {near: extra * MIB})[3]
            distances.append(0.9 * radius if cut is None else cut)
        short = sum(d < 0.9 * radius for d in distances) / len(points)
        worst = statistics.quantiles(distances, n=10)[0]
        print(f"  +{extra} MiB: to {statistics.median(distances):.0f} m, worst tenth {worst:.0f} m, short at {short:.0%}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("game")
    parser.add_argument("grid")
    parser.add_argument("mode", choices=("at", "reach", "check"))
    parser.add_argument("values", nargs="*")
    parser.add_argument("--add", action="append", default=[], metavar="STREAM=MIB")
    parser.add_argument("--mb", default="25,20,8", help="budgets of high, medium, low")
    parser.add_argument("--names", action="store_true")
    args = parser.parse_args()
    toc = load_tocs(args.game)
    with open(args.grid, encoding="utf-8") as f:
        grids = json.load(f)
    budgets = [int(v) for v in args.mb.split(",")]
    parts = [(n, cells(g["grid"], toc), r, b) for g, (n, r, _), b in zip(grids, PARTITIONS, budgets)]
    extra = {}
    for value in args.add:
        name, mib = value.rsplit("=", 1)
        extra[name.replace("/", "\\")] = int(float(mib) * MIB)
    if args.mode == "reach":
        for name, items, radius, budget in parts[:2]:
            print(name, budget, "MB")
            reach(items, radius, budget)
    elif args.mode == "at":
        for value in args.values:
            point = tuple(float(v) for v in value.split(","))
            print(value)
            for name, items, radius, budget in parts:
                names, used, wanted, cut = pick(items, point, radius, budget * MIB, extra)
                tail = "all in reach fit" if cut is None else f"cut at {cut:.0f} m"
                print(f"  {name}: {len(names)} streams, {used / MIB:.1f} of {wanted / MIB:.1f} MiB, {tail}")
                if args.names:
                    print("   ", *names, sep="\n    ")
    else:
        good = bad = 0
        for path in args.values:
            before = {}
            with open(path, encoding="utf-8") as f:
                for line in f:
                    sample = json.loads(line)
                    loaded = {s.strip().lower().removesuffix(".str") for s in sample["streams"]}
                    for name, items, radius, budget in parts[:2]:
                        known = {i[2].lower() for i in items}
                        have = loaded & known
                        want = before.get(name, set())
                        for _ in range(8):  # until the bonus changes nothing more
                            last = want
                            want = {n.lower() for n in pick(items, sample["pos"], radius, budget * MIB, extra, want)[0]}
                            if want == last:
                                break
                        before[name] = have
                        if have == want:
                            good += 1
                        else:
                            bad += 1
                            print(sample.get("tag"), name, "missing", sorted(want - have), "extra", sorted(have - want))
        print("match", good, "differ", bad)


if __name__ == "__main__":
    main()
