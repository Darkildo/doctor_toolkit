#!/usr/bin/env python3
"""Check the camera-space measurements in sun_space.csv (game-bench.md §127).

PC 1.0.789.0, freecam yaw and pitch in degrees. At *0x0110B414 the
direction is at +0x1D0, matrix at +0x210 (row major), colour at +0xD0.
The three matrix entries are the depth column without translation.
For Havana's two pairs only: the second matrix at +0x2E0, shadow
density at 0x0110AC2C and the four factors at *0x0110B3DC + 0x1F0.
Run with no arguments, or pass --hourly to print the measured world paths.
"""
import argparse
import csv
import math
from itertools import combinations
from pathlib import Path


def unit(v):
    length = math.hypot(*v)
    return tuple(x / length for x in v)


def world(v, yaw, pitch):
    """Undo the free_camera rotation (live/view.rs and live.rs::pose_looking)."""
    a, b = math.radians(yaw), math.radians(pitch)
    sa, ca, sb, cb = math.sin(a), math.cos(a), math.sin(b), math.cos(b)
    x, y, z = v
    return (ca * x - sa * sb * y + sa * cb * z,
            cb * y + sb * z,
            -sa * x - ca * sb * y + ca * cb * z)


def check(path, hourly):
    groups = {}
    matrix_error = 0.0
    rotation_error = 0.0
    vertical_count = 0
    with path.open() as f:
        for row in csv.DictReader(f):
            city, at = row["city"], row["time"]
            yaw, pitch = float(row["yaw"]), float(row["pitch"])
            v = tuple(float(row[k]) for k in ("vx", "vy", "vz"))
            column = tuple(float(row[k]) for k in ("m02", "m12", "m22"))
            colour = tuple(float(row[k]) for k in ("r", "g", "b", "w"))
            assert abs(math.hypot(*v) - 1) < 1e-6
            matrix_error = max(matrix_error, math.dist(v, unit(column)))
            direction = world(v, yaw, pitch)
            if row["density"]:
                second = tuple(float(row[k]) for k in ("vertical02", "vertical12", "vertical22"))
                assert math.dist(world(unit(second), yaw, pitch), (0, -1, 0)) < 1e-6
                d = float(row["density"])
                factors = tuple(float(row[k]) for k in ("ax", "ay", "az", "aw"))
                assert math.dist(factors, (1 - d, 1 - 2 * d, d, 2 * d)) < 1e-6
                vertical_count += 1
            group = groups.setdefault((city, at), {})
            assert (yaw, pitch) not in group
            group[yaw, pitch] = (direction, colour)
    assert vertical_count == 7
    assert sum(map(len, groups.values())) == 91
    for city in ("cuba", "miami", "queens"):
        for hour in range(24):
            at = f"{hour:02d}:00"
            direction, colour = groups[city, at][0, 0]
            if hourly:
                print(city, at, *(f"{x:.6f}" for x in direction + colour))
        for at in ("12:03", "18:03"):
            group = groups[city, at]
            reference, colour = group[0, 0]
            assert (90, 0) in group
            for other, sample in group.values():
                rotation_error = max(rotation_error, math.dist(other, reference))
                assert sample == colour, (city, at, sample, colour)
            print(city, at, "world", *(f"{x:.6f}" for x in reference))
    for first, second in combinations(("cuba", "miami", "queens"), 2):
        distances = []
        for hour in range(24):
            at = f"{hour:02d}:00"
            a = groups[first, at][0, 0][0]
            b = groups[second, at][0, 0][0]
            distances.append(math.dist(a, b))
        print(f"{first} vs {second}: max hourly L2 distance {max(distances):.3g}")
        assert max(distances) < 1e-6
    assert matrix_error < 1e-6 and rotation_error < 1e-6
    print(f"max L2 distance: matrix {matrix_error:.3g}, rotation {rotation_error:.3g}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hourly", action="store_true")
    check(Path(__file__).with_suffix(".csv"), parser.parse_args().hourly)
