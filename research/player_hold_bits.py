#!/usr/bin/env python3
"""Who sets the bits of Player+0x249C that count the time of a move
(docs/analysis/game-bench.md §150.4): 9..15 of the table in interactions.md §3.

EARS_GF2_DIR must point at the game. Walks the code of godfather2.exe and
prints every instruction that sets a bit of that word: with a mask at the
offset 0x249C (also seen from the bases inside the object, 0x3C, 0x48, 0x58
and 0x394), with a mask after `add reg, 0x249C`, and the calls of the setter
0x006901B0 with their number. A write the script cannot decide is printed as
"unknown". Exit code 1 when bit 9, 13 or 14 is set somewhere.
"""
import struct
import sys

import capstone

from exe_dis import Exe

WORD, SETTER = 0x249C, 0x6901B0
BASES = (0, 0x3C, 0x48, 0x58, 0x394)
WATCHED = {9, 13, 14}
# push 0x46 stands before the jump at 0x00850B3D, bit 70 is in another word
KNOWN = {0x850B51: 0x46}


def bits(mask):
    return [i for i in range(32) if mask >> i & 1]


def main():
    exe = Exe()
    md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_32)
    md.detail = True
    found, unknown = [], []
    name, base, _, raw, size = next(s for s in exe.secs if s[0] == ".text")
    code = exe.d[raw:raw + size]

    def one(at):
        return next(md.disasm(code[at:at + 15], base + at), None)

    def note(ins, value, how):
        if value is None:
            unknown.append((ins.address, how, "%s %s" % (ins.mnemonic, ins.op_str)))
        else:
            found.append((ins.address, how, value))

    for sub in BASES:
        want = WORD - sub
        pat = struct.pack("<I", want)
        at = code.find(pat)
        while at >= 0:
            for back in (2, 3):
                ins = one(at - back)
                if not ins or ins.disp_offset != back or ins.disp != want:
                    continue
                dst = ins.operands[0]
                if ins.mnemonic in ("or", "xor", "mov", "bts") and dst.type == capstone.x86.X86_OP_MEM:
                    if dst.mem.index or dst.size != 4:
                        break
                    src = ins.operands[1]
                    imm = src.imm & 0xFFFFFFFF if src.type == capstone.x86.X86_OP_IMM else None
                    if sub == 0 or imm is not None and ins.mnemonic == "or":
                        note(ins, None if imm is None else bits(imm), "+0x%X" % want)
                break
            # add reg, 0x249C: follow a few instructions for a mask at [reg]
            if sub == 0 and (code[at - 1] == 5 or 0xC0 <= code[at - 1] <= 0xC7):
                add = one(at - 1) if code[at - 1] == 5 else one(at - 2)
                if add and add.mnemonic == "add":
                    reg, pos = add.operands[0].reg, at + 4
                    for _ in range(4):
                        ins = one(pos)
                        if not ins:
                            break
                        pos += ins.size
                        ops = ins.operands
                        if ins.mnemonic == "or" and ops[0].type == capstone.x86.X86_OP_MEM \
                                and ops[0].mem.base == reg and ops[0].mem.disp == 0:
                            imm = ops[1].imm & 0xFFFFFFFF if ops[1].type == capstone.x86.X86_OP_IMM else None
                            note(ins, None if imm is None else bits(imm), "after add")
            at = code.find(pat, at + 1)

    calls = 0
    for at in range(len(code) - 5):
        if code[at] != 0xE8 or (base + at + 5 + struct.unpack_from("<i", code, at + 1)[0]) & 0xFFFFFFFF != SETTER:
            continue
        calls += 1
        number = KNOWN.get(base + at)
        for k in range(2, 14):  # the nearest push imm8 that decodes up to the call
            if number is not None:
                break
            if code[at - k] != 0x6A:
                continue
            pos, ok = at - k, False
            while pos < at:
                ins = one(pos)
                if not ins:
                    break
                pos += ins.size
            ok = pos == at
            if ok:
                number = code[at - k + 1]
                break
        if number is None:
            unknown.append((base + at, "setter", "number not constant"))
        elif number < 32:
            found.append((base + at, "setter", [number]))
    for va, how, which in sorted(found):
        print("%08X %-10s %s" % (va, how, " ".join(map(str, which))))
    for va, how, text in sorted(unknown):
        print("%08X %-10s unknown: %s" % (va, how, text))
    hit = [f for f in found if WATCHED & set(f[2])]
    print("%d calls of the setter; bits 9, 13, 14 set at: %s" % (calls, ["%08X" % f[0] for f in hit] or "nowhere"))
    return bool(hit)


if __name__ == "__main__":
    sys.exit(main())
