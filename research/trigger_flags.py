#!/usr/bin/env python3
"""Lists every instruction of The Godfather II (PC 1.0.789.0) that reads or
writes the flags of TriggerBase (attribute 8), and the bits it uses.

Usage: EARS_GF2_DIR=<game dir> trigger_flags.py

The flags are the word +0x1C4 of the object and +0x188 of its listener
(object +0x3C). The code of the triggers is walked from the methods of the
tables below through the direct calls inside the two ranges of the triggers.
The script fails when an instruction uses the bit with value 2: no such one
exists, the bit has no effect. Needs `capstone`; the executable is only read.
"""
import os
import re
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import bus_sites  # noqa: E402

TABLES = {0xE36010: "TriggerBase", 0xD81A60: "the class with TriggerFilter", 0xD81DB0: "TriggerBox",
          0xD820D0: "TriggerHurt", 0xD82440: "TriggerSphere"}
RANGES = ((0x4C0D00, 0x4C2700), (0x900000, 0x906000))
SHOW = re.compile(r"\[(e[a-ds][xi]) \+ (0x1c4|0x188)\]")


def walk(exe, start):
    """The instructions of a function, over its jumps."""
    todo, seen = [start], {}
    while todo:
        at = todo.pop()
        while at not in seen:
            ins = next(exe.md.disasm(exe.code[at - exe.tb:at - exe.tb + 16], at, 1), None)
            if ins is None or ins.mnemonic == "int3":
                break
            seen[at] = ins
            if ins.mnemonic[0] == "j":
                to = bus_sites.num(ins.op_str)
                if to and abs(to - start) < 0x1000:
                    todo.append(to)
                if ins.mnemonic == "jmp":
                    break
            if ins.mnemonic == "ret":
                break
            at += ins.size
    return [seen[a] for a in sorted(seen)]


def bits(ins, after):
    """The masks used on the flags that `ins` touches; None for a plain copy."""
    last = ins.op_str.split(", ")[-1]
    if ins.mnemonic in ("test", "and", "or", "xor") and bus_sites.num(last) is not None:
        mask = bus_sites.num(last)
        return {~mask & 0xFFFFFFFF if ins.mnemonic == "and" else mask}
    if ins.mnemonic != "mov" or ins.op_str.startswith("dword ptr"):
        return None
    reg, masks = ins.op_str.split(",")[0], set()
    names = {reg, reg[1] + "l"}
    for other in after:
        first, _, second = other.op_str.partition(", ")
        value = bus_sites.num(second) if second else None
        if first in names and other.mnemonic in ("test", "and", "or") and value is not None:
            masks.add(~value & 0xFFFFFFFF if other.mnemonic == "and" and value > 0xFF else value)
        elif first in names and other.mnemonic in ("shr", "bt"):
            masks.add(1 << (value or 0))
        elif first == reg or other.mnemonic == "call":
            break
    return masks


def main():
    game = os.environ.get("EARS_GF2_DIR")
    if not game:
        sys.exit(__doc__)
    exe = bus_sites.Exe(os.path.join(game, "godfather2.exe"))
    todo, code = set(), {}
    for table in TABLES:
        at = exe.off(table)
        while True:
            method = struct.unpack_from("<I", exe.d, at)[0]
            if not exe.tb <= method < exe.tb + len(exe.code):
                break
            todo.add(method)
            at += 4
    done = set()
    while todo:
        start = todo.pop()
        done.add(start)
        body = walk(exe, start)
        for n, ins in enumerate(body):
            code[ins.address] = (ins, body[n + 1:n + 14])
            to = bus_sites.num(ins.op_str) if ins.mnemonic in ("call", "jmp") else None
            if to and to not in done and any(a <= to < z for a, z in RANGES):
                todo.add(to)
    used = set()
    for at, (ins, after) in sorted(code.items()):
        found = SHOW.search(ins.op_str)
        if not found or not any(a <= at < z for a, z in RANGES) or "xmm" in ins.op_str or ins.mnemonic == "lea":
            continue
        masks = bits(ins, after)
        used |= masks or set()
        print("0x%08X  %-4s %-40s %s" % (at, ins.mnemonic, ins.op_str,
                                         "copy" if masks is None else " ".join(map(hex, sorted(masks))) or "copy"))
    print("%d functions; masks %s" % (len(done), " ".join(map(hex, sorted(used)))))
    if any(m & 2 for m in used):
        sys.exit("the bit with value 2 is used")


if __name__ == "__main__":
    main()
