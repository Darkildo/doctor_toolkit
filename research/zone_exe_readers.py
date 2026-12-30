#!/usr/bin/env python3
"""Where the exe reads the cell flags of the world grid, the water bit of
the ground and the object `ZoneWorld` (game-bench.md §145).

Usage: EARS_GF2_DIR=GAME python3 research/zone_exe_readers.py

Every use is searched for again; the lists in the code are what was read by
hand. A new or a missing one stops the script. PC 1.0.789.0.
"""
import re
import struct

from exe_dis import Exe

exe = Exe()
base, raw, size = exe.text()


def at(va):
    return next(exe.md.disasm(exe.d[exe.off(va) : exe.off(va) + 16], va))


def module(lo, hi):
    """Instructions of a module, resynchronised after the gaps."""
    while lo < hi:
        for i in exe.md.disasm(exe.d[exe.off(lo) : exe.off(hi)], lo):
            yield i
            lo = i.address + i.size
        lo += 1


def expect(title, found, known):
    print(title)
    for a, t in sorted(found.items()):
        print(f"  {a:08X}  {t}")
    assert sorted(found) == sorted(known), [f"{a:08X}" for a in set(found) ^ set(known)]


def shows(va, *parts):
    i = at(va)
    t = f"{i.mnemonic} {i.op_str}"
    assert all(p in t for p in parts), f"{va:08X} {t}"
    print(f"  {va:08X}  {t}")


GRID = 0x00887000, 0x00891400
cells, node = {}, {}
for i in module(*GRID):
    t = f"{i.mnemonic} {i.op_str}"
    if "+ 0x51]" in t:
        cells[i.address] = t
    if re.search(r"(?<![dq])word ptr \[e(?!sp)\w\w \+ 0x10\]", t):
        node[i.address] = t
expect("byte +0x51 of a cell", cells, [
    0x0088A8BF, 0x0088A8C5, 0x0088AA84, 0x0088AA93, 0x0088AC87, 0x0088BA47,
    0x0088BA4D, 0x0088BAF5, 0x0088BB5D, 0x0088BE80, 0x0088C795])
print("the last one builds the word of the node: bit 1 -> 9, bit 2 -> 0x10, bit 4 -> nothing")
shows(0x0088C798, "test", "1")
shows(0x0088C7A3, "test", "2")
shows(0x0088C7A7, "or", "0x10")
expect("word +0x10 of a node", node, [
    0x00887DF3, 0x00887E11, 0x0088A8B2, 0x0088A933, 0x0088AAF1])

print("water: bit 0x8000 of word 1 of the ground's material")
shows(0x00805FC1, "+ 0x490]")
shows(0x00805FC7, "shr", "0xf")
shows(0x00805FDC, "+ 0x288]")
shows(0x007F8F10, "+ 0x490]")
shows(0x0085B59E, "+ 4], 0x8000")
shows(0x009A76A4, "0x8000")

print("ZoneWorld: every use of *0x012233AC")
found = {}
for m in re.finditer(re.escape(struct.pack("<I", 0x012233AC)), exe.d[raw : raw + size]):
    va = base + m.start()
    for k in (2, 1):
        i = at(va - k)
        if i.size >= k + 4 and "[0x12233ac]" in i.op_str:
            found[i.address] = f"{i.mnemonic} {i.op_str}"
            break
    else:
        found[va] = "?"
loads = [
    0x0040E730, 0x00478F2E, 0x004BA018, 0x004BA20A, 0x004BA790,
    0x009771AB, 0x00977C58, 0x009793F7, 0x0097AD1E]
expect("  loads and stores", found, loads + [
    a for a, t in found.items() if t.startswith(("and", "mov dword", "cmp"))])
# What follows a load: the list of records (+0x58..+0x60) or the clip planes
# (+0x68, +0x6C). Two getters (0x0040E730, 0x004BA790) have no caller.
near = {}
for a in loads:
    for i in exe.md.disasm(exe.d[exe.off(a) : exe.off(a) + 0x60], a):
        m = re.search(r"\[e(?!sp|bp)\w\w \+ (0x[0-9a-f]+)\]", i.op_str)
        if a in (0x0097AD1E,) and m and i.mnemonic == "fld":
            near[i.address] = f"{i.mnemonic} {i.op_str}"
expect("  fields read right after a load", near, [0x0097AD23, 0x0097AD29])
# The object's own methods: the colour (+0x64) and the fog (+0x70..+0x158)
# are written by the constructor, its defaults and the reader, and copied from
# the first set to the others. No load of them.
own = {}
for i in module(0x00478240, 0x00479330):
    m = re.search(r"(\w+), (?:\w+ ptr )?\[e(?!sp|bp)\w\w \+ (0x[0-9a-f]+)\]", i.op_str)
    if m and i.mnemonic.startswith(("mov", "fld", "cmp")) and 0x64 <= int(m[2], 16) <= 0x15B:
        own[i.address] = f"{i.mnemonic} {i.op_str}"
# 0x0047875C is a virtual call of a record of the list, not a field.
expect("loads at +0x64..+0x15B in the methods of the class", own, [0x0047875C])
