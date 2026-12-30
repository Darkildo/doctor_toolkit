#!/usr/bin/env python3
"""Numbers of a pad record that godfather2.exe never reads: 0x38, 0x3C, 0x50,
0x54, 0xB8-0xD0, 0x200-0x228 (docs/analysis/game-bench.md §150.7).

EARS_GF2_DIR must point at the game. A record is reached only through the
facial block (Sentient +0x1BC8): +4 current, +8 previous, +0xC next, +0x10
overlay. Code outside the module 0x007EE700..0x007F3400 calls its getters and
never loads these pointers. The script lists every access of the module at the
offsets above; each must belong to another object named in OWNER.
"""
import re
import struct
import sys

import capstone
from capstone import x86

from exe_dis import Exe

MODULE = (0x7EE700, 0x7F3400)
UNREAD = {0x38, 0x3C, 0x50, 0x54, *range(0xB8, 0xD4, 4), *range(0x200, 0x22C, 4)}
OWNER = {  # function start: the object the offset belongs to
    0x7EE730: "settings *0x0112BB50", 0x7EF070: "pad file: +0x38 is the first record",
    0x7EF230: "pad file", 0x7F0740: "pad file", 0x7EF360: "facial block", 0x7EF4D0: "facial block",
    0x7EFB40: "facial block", 0x7EFFF0: "facial block and pose", 0x7F0500: "attitude object",
    0x7F05F0: "attitude object", 0x7F0630: "attitude object", 0x7F1B60: "attitude object",
    0x7F07C0: "facial block", 0x7F17A0: "facial block", 0x7F1C30: "facial block, constructor",
    0x7F2380: "settings *0x0112BB50", 0x7F24A0: "settings *0x0112BB50", 0x7F2700: "pad file",
    0x7F2890: "pad file", 0x7F3030: "pad file",
    0x7F30E0: "channel of six numbers from index 11, 17, 23 or 29",
    0x7F3200: "channel of six numbers from index 11, 17, 23 or 29",
}
OUTSIDE = [0x1BC8 - sub for sub in (0, 0x3C, 0x48, 0x58, 0x394, 0x3C0)]


def main():
    exe = Exe()
    md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_32)
    md.detail = True
    base, raw, size = next((s[1], s[3], s[4]) for s in exe.secs if s[0] == ".text")
    code = exe.d[raw:raw + size]
    starts = [0] + [m.end() for m in re.finditer(rb"\xcc{2,}", code)]
    bad = holders = 0
    for a, b in zip(starts, starts[1:] + [len(code)]):
        body, va = code[a:b].rstrip(b"\xcc"), base + a
        inside = MODULE[0] <= va < MODULE[1]
        if not inside and not any(struct.pack("<I", o) in body for o in OUTSIDE):
            continue
        block, record = set(), set()
        for ins in md.disasm(body, va):
            memory = [o.mem for o in ins.operands if o.type == x86.X86_OP_MEM]
            for mem in memory:
                if mem.base in record:
                    bad += 1
                    print("%08X %08X reads a record outside the module" % (va, ins.address))
                if inside and mem.disp in UNREAD and mem.base not in (0, x86.X86_REG_ESP, x86.X86_REG_EBP):
                    owner = OWNER.get(va)
                    bad += owner is None
                    print("%08X %s %s: %s" % (ins.address, ins.mnemonic, ins.op_str, owner or "UNKNOWN"))
            ops = ins.operands
            if inside or not ops or ops[0].type != x86.X86_OP_REG or ins.mnemonic in ("cmp", "test", "push"):
                continue
            reg, new = ops[0].reg, None
            if ins.mnemonic == "mov" and len(ops) > 1:
                if ops[1].type == x86.X86_OP_MEM:
                    if ops[1].mem.disp in OUTSIDE and ops[1].mem.base:
                        new = block
                        holders += 1
                    elif ops[1].mem.base in block and ops[1].mem.disp in (4, 8, 0xC, 0x10):
                        new = record
                elif ops[1].type == x86.X86_OP_REG:
                    new = block if ops[1].reg in block else record if ops[1].reg in record else None
            block.discard(reg)
            record.discard(reg)
            if new is not None:
                new.add(reg)
    print("%d loads of the block outside the module; unexplained: %d" % (holders, bad))
    return bad != 0


if __name__ == "__main__":
    sys.exit(main())
