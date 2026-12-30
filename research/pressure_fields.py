#!/usr/bin/env python3
"""Which fields of F2FPressureSettings the code of godfather2.exe can read
(docs/analysis/game-bench.md §150.6).

EARS_GF2_DIR must point at the game. A settings object is reached only
through the pressure component (+0x1C: the object + 0x3C), and the component
through its index in the global 0x0112AFB8 or the getter 0x006AD770. So the
script takes every function that names the global or calls the getter, plus
the methods of the component itself (0x0078A000..0x0078C000), and lists the
accesses at the offset of each field, from the object (+0x40 + 4*i) and from
the handle (-0x3C). The registers are not followed: a line is a candidate to
read by eye, an empty line means that no such function has the offset at all.
"""
import collections
import re
import struct
import sys

import capstone
from capstone import x86

from exe_dis import Exe

INDEX, GETTER, METHODS = 0x0112AFB8, 0x006AD770, (0x78A000, 0x78C000)


def main():
    exe = Exe()
    md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_32)
    md.detail = True
    base, raw, size = next((s[1], s[3], s[4]) for s in exe.secs if s[0] == ".text")
    code = exe.d[raw:raw + size]
    # functions are separated by at least two int3
    starts = [0] + [m.end() for m in re.finditer(rb"\xcc{2,}", code)]
    index = struct.pack("<I", INDEX)
    chosen = []
    for a, b in zip(starts, starts[1:] + [len(code)]):
        body = code[a:b].rstrip(b"\xcc")
        va = base + a
        hit = index in body or METHODS[0] <= va < METHODS[1] or any(
            body[i] == 0xE8 and (va + i + 5 + struct.unpack_from("<i", body, i + 1)[0]) & 0xFFFFFFFF == GETTER
            for i in range(len(body) - 4))
        if hit:
            chosen.append((va, body))
    readers = collections.defaultdict(list)
    for va, body in chosen:
        for ins in md.disasm(body, va):
            for op in ins.operands:
                if op.type != x86.X86_OP_MEM or op.mem.index or not op.mem.base \
                        or op.mem.base in (x86.X86_REG_ESP, x86.X86_REG_EBP):
                    continue
                for how, off in (("object", op.mem.disp), ("handle", op.mem.disp + 0x3C)):
                    n, rest = divmod(off - 0x40, 4)
                    if rest == 0 and 1 <= n <= 57 and op.size == 4:
                        readers[n].append((ins.address, how, "%s %s" % (ins.mnemonic, ins.op_str)))
    print("%d functions" % len(chosen))
    only = {int(a) for a in sys.argv[1:]}
    for n in range(1, 58):
        if only and n not in only:
            continue
        print("%2d +0x%03X: %d" % (n, 0x40 + 4 * n, len(readers[n])))
        for va, how, text in readers[n] if only else []:
            print("    %08X %-6s %s" % (va, how, text))
    return 0


if __name__ == "__main__":
    sys.exit(main())
