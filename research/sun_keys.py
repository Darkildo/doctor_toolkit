#!/usr/bin/env python3
"""Sun direction and colour from the EARSLightMessage keys (renderer.md §10.4).

PC 1.0.789.0. Reads the JSON of
  doctor-toolkit logic-export --type simgroup --stream gf2/CITY/local.str -o OUT GAME
for cuba, miami and queens and compares every street reading of sun_space.csv
with the keys: rotation by slerp, colour and intensity separately and linearly.

  python3 research/sun_keys.py OUT            the comparison
  python3 research/sun_keys.py OUT --keys     the keys of every sequence
"""
import argparse
import csv
import json
import math
from pathlib import Path

from sun_space import world

DAY = 86400
MESSAGE, KEY, SYSTEM = "82222d2e", "20162d3e", "b390b11a"
SUN = "2fcac737a94d8c2d"  # directional_key of gf2/globals_global
STREET = {"cuba": "43c0c8374d25ed06", "miami": "42c0c837c30ce85e", "queens": "43c0c8375974f14c"}


def quaternion(m):
    r = [m[0:3], m[4:7], m[8:11]]
    trace = r[0][0] + r[1][1] + r[2][2]
    best = max(range(4), key=lambda i: [trace, r[0][0], r[1][1], r[2][2]][i])
    if best == 0:
        s = math.sqrt(trace + 1) * 2
        q = [(r[1][2] - r[2][1]) / s, (r[2][0] - r[0][2]) / s, (r[0][1] - r[1][0]) / s, s / 4]
    else:
        i, j, k = best - 1, best % 3, (best + 1) % 3
        s = math.sqrt(1 + r[i][i] - r[j][j] - r[k][k]) * 2
        q = [0.0] * 4
        q[i], q[3] = s / 4, (r[j][k] - r[k][j]) / s
        q[j], q[k] = (r[i][j] + r[j][i]) / s, (r[i][k] + r[k][i]) / s
    size = math.sqrt(sum(x * x for x in q))
    return [x / size for x in q]


def slerp(t, a, b):
    d = sum(x * y for x, y in zip(a, b))
    if d < 0:
        b, d = [-x for x in b], -d
    if d > 0.99999:
        return a
    w = math.acos(d)
    return [(math.sin((1 - t) * w) * x + math.sin(t * w) * y) / math.sin(w) for x, y in zip(a, b)]


def forward(q):
    x, y, z, w = q
    return 2 * (x * z + y * w), 2 * (y * z - x * w), 1 - 2 * (x * x + y * y)


def flat(value):
    return [x for r in value for x in (r if isinstance(r, list) else [r])]


def sequences(root, city):
    found = {}
    files = list((root / "gf2" / city / "local").glob("*simgroup*.json"))
    if not files:
        raise SystemExit(f"no simgroup of gf2/{city}/local in {root}")
    for path in files:
        for item in json.loads(path.read_text())["objects"]:
            if item["class"] != MESSAGE:
                continue
            p = {x["class"]: {a["index"]: a["value"] for a in x["attrs"]} for x in item["packets"]}
            at, light = p[KEY], p[MESSAGE]
            if not light.get(0, "").startswith(SUN):
                continue
            rgb = int(light[3], 16)
            found.setdefault(at[4][:16], []).append({
                "time": at.get(0, 0) * 3600 + at.get(1, 0) * 60 + at.get(2, 0),
                "turn": quaternion(flat(p[SYSTEM][1])),
                "rgb": [(rgb >> s & 255) / 255 for s in (0, 8, 16)],
                "power": light.get(4, 0), "hold": light.get(12, 0), "between": light.get(13, 0),
            })
    return {k: sorted(v, key=lambda x: x["time"]) for k, v in found.items()}


def between(keys, time):
    last = max((i for i, k in enumerate(keys) if k["time"] <= time), default=len(keys) - 1)
    a, b = keys[last], keys[(last + 1) % len(keys)]
    return a, b, (time - a["time"]) % DAY / ((b["time"] - a["time"]) % DAY)


def sun(keys, time):
    """Direction of the rays in the world and the colour the shader gets."""
    a, b, t = between([k for k in keys if not k["between"]], time)
    ray = forward(slerp(t, a["turn"], b["turn"]))
    a, b, t = between(keys, time)
    power = a["power"] + (b["power"] - a["power"]) * t
    return ray, [(x + (y - x) * t) * power for x, y in zip(a["rgb"], b["rgb"])]


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("root", type=Path)
    parser.add_argument("--keys", action="store_true")
    args = parser.parse_args()
    table = Path(__file__).with_name("sun_space.csv")
    rows = [r for r in csv.DictReader(table.open()) if r["yaw"] == "0" and r["pitch"] == "0"]
    for city, street in STREET.items():
        found = sequences(args.root, city)
        if args.keys:
            for name, keys in found.items():
                print(city, name, "street" if name == street else "")
                for k in keys:
                    clock = "%02d:%02d:%02d" % (k["time"] // 3600, k["time"] // 60 % 60, k["time"] % 60)
                    print("  ", clock, "ray %.4f %.4f %.4f" % forward(k["turn"]), "rgb %.3f %.3f %.3f" % tuple(k["rgb"]),
                          "power %.3f hold %.2e between %d" % (k["power"], k["hold"], k["between"]))
            continue
        angles, colours = [], []
        for r in (r for r in rows if r["city"] == city):
            time = int(r["time"][:2]) * 3600 + int(r["time"][3:]) * 60
            ray, rgb = sun(found[street], time)
            seen = world([float(r[k]) for k in ("vx", "vy", "vz")], 0, 0)
            cos = max(-1, min(1, sum(x * y for x, y in zip(ray, seen))))
            angles.append((math.degrees(math.acos(cos)), r["time"]))
            colours += [abs(float(r[k]) / v - 1) for k, v in zip("rgb", rgb)]
        angles.sort(reverse=True)
        print(city, len(angles), "readings, colour within %.2f %%," % (100 * max(colours)),
              "largest angles", ", ".join("%s %.3f°" % (t, a) for a, t in angles[:6]))


if __name__ == "__main__":
    main()
