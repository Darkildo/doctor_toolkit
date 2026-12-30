#!/usr/bin/env python3
"""Check the numbers of docs/analysis/game-bench.md §150 (an NPC throws a bottle).

EARS_GF2_DIR must point at the game. Reads godfather2.exe only: the methods of
ThrowableItem and NPC, the constants of the ballistic function 0x0084F820, and
compares its arc with the flight recorded in the session `t6F`.
"""
import math
import struct
import sys

from exe_dis import Exe

THROWABLE = {0x160: 0x707950, 0x17C: 0x70AA10, 0x198: 0x70D410, 0x19C: 0x70CC50,
             0x1A0: 0x70BDE0, 0x1A4: 0x70BDF0}
NPC = {0x238: 0x72A450, 0x248: 0x72FE10, 0x24C: 0x72D210, 0x250: 0x800A20, 0x264: 0x72B9E0,
       0x268: 0x7F95C0}
# time of the log line and position of the bottle; the first is the hand
TRACK = [(8.647, -503.25, 7.71, -245.08), (8.748, -505.36, 7.86, -245.63),
         (8.850, -507.41, 7.92, -246.16), (8.948, -509.42, 7.87, -246.69),
         (9.050, -511.38, 7.73, -247.20), (9.147, -513.30, 7.50, -247.70)]
START, AIM = (-502.17, 7.59, -244.80), (-514.512, 7.615, -248.014)


def velocity(delta, speed, k, half, g):
    """0x0084F820: the horizontal speed is given, the vertical one is found."""
    flat = math.hypot(delta[0], delta[2])
    t = flat / speed
    return delta[0] / t, -(t - (delta[1] / t * k + t * half)) * g, delta[2] / t, t


def main():
    exe = Exe()
    bad = 0
    for title, table, slots in (("ThrowableItem", 0xD61640, THROWABLE), ("NPC", 0xD626D8, NPC)):
        for off, want in slots.items():
            got = exe.u32(table + off)
            bad += got != want
            print("%-14s +0x%03X %08X %s" % (title, off, got, "ok" if got == want else "WRONG"))
    k, half, g = (struct.unpack("<f", struct.pack("<I", exe.u32(a)))[0] for a in (0xD74F54, 0xD5C458, 0xE4499C))
    vx, vy, vz, t = velocity([b - a for a, b in zip(START, AIM)], 22.5, k, half, g)
    print("start velocity %.2f %.2f %.2f, flight %.2f s" % (vx, vy, vz, t))
    span = TRACK[-1][0] - TRACK[0][0]
    flat = math.hypot(TRACK[-1][1] - TRACK[0][1], TRACK[-1][3] - TRACK[0][3]) / span
    v = [(b[2] - a[2]) / (b[0] - a[0]) for a, b in zip(TRACK, TRACK[1:])]
    fall = (v[-1] - v[0]) / ((TRACK[-1][0] + TRACK[-2][0] - TRACK[1][0] - TRACK[0][0]) / 2)
    print("recorded: %.1f m/s flat, vertical acceleration %.1f" % (flat, fall))
    bad += not (abs(flat - 22.5) < 3 and abs(fall - g) < 1.5)
    return bad


if __name__ == "__main__":
    sys.exit(1 if main() else 0)
