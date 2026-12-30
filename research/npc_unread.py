#!/usr/bin/env python3
"""NPC attributes 10-12 have no reader; 51 and 54 have one each
(docs/analysis/game-bench.md §150.6). EARS_GF2_DIR must point at the game.

An NPC field is addressed from the object or from one of its sub-objects
(+0x3C messages, +0x48 handle, +0x394 damage, +0x3C0). The script lists the
instructions with such a displacement: from the object in the whole program,
from a sub-object in the code of the NPC (NPC_CODE), and stops at a load that
is not explained in KNOWN. The player keeps other numbers at these offsets.
"""
import struct
import sys

import capstone

from exe_dis import Exe

NPC_CODE = (0x710000, 0x793000)
BASES = (0, 0x3C, 0x48, 0x394, 0x3C0)
FIELDS = {10: 0x1FB4, 11: 0x1FB8, 12: 0x1FBC, 51: 0x2100}
OTHER = "NPC +0x1F6C from the object: a structure of 0x2C bytes (0x00722250)"
KNOWN = {
    0x7C41B3: "Player, grab geometry", 0x7C41CF: "Player, grab geometry",
    0x7C472B: "Player, grab geometry", 0x7C4747: "Player, grab geometry",
    0x7AF9AD: "Player, turn towards +0x2894", 0x7AF9DA: "Player, turn towards +0x2894",
    0x7384C1: "NPC +0x213C: esi is the object + 0x3C (0x0073847B reads the priority +0x216C)",
    0x7327B9: OTHER, 0x73EDF6: OTHER, 0x73F074: OTHER, 0x75584F: OTHER, 0x7768D4: OTHER,
    0x776E20: OTHER, 0x777F47: OTHER, 0x733840: "NPC +0x20B8 from the object",
    0x737229: "READER of 51: edi is the object + 0x394", 0x737255: "READER of 51",
}
TEXT = {  # 51: the score event; 54: the bits of the target that make the score 0
    0x7371F1: "lea ecx, [edi - 0x394]", 0x737263: "call 0x894c40", 0x73726E: "mov dword ptr [edi + 0x1d6c], 0",
    0x72B93F: "cmp dword ptr [edi + 0x1ed4], 0x637b907", 0x72B97E: "mov eax, dword ptr [esi + 0x1f5c]",
    0x72B986: "shr ecx, 9", 0x72B98E: "shr eax, 0xa", 0x72B9BE: "xorps xmm0, xmm0",
}


def main():
    exe = Exe()
    md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_32)
    base, raw, size = next((s[1], s[3], s[4]) for s in exe.secs if s[0] == ".text")
    code = exe.d[raw:raw + size]
    unknown = 0
    for n, field in FIELDS.items():
        for sub in BASES:
            want, text = struct.pack("<I", field - sub), hex(field - sub) + "]"
            i = code.find(want)
            while i >= 0:
                for k in (4, 3, 2, 1):
                    ins = next(md.disasm(code[i - k:i + 12], base + i - k), None)
                    if not ins or ins.size < k + 4 or text not in ins.op_str or ins.mnemonic not in (
                            "movss", "mov", "fld", "fstp", "lea", "cmp", "add", "comiss"):
                        continue
                    if sub and not NPC_CODE[0] <= ins.address < NPC_CODE[1]:
                        break
                    store = ins.mnemonic == "fstp" or ins.mnemonic in ("mov", "movss", "add") \
                        and ins.op_str.split(",")[0].endswith("]")
                    who = "store" if store else KNOWN.get(ins.address, "UNKNOWN LOAD")
                    unknown += who == "UNKNOWN LOAD"
                    print("NPC %d +0x%X (+0x%X): %08X %s %s: %s" % (
                        n, field, sub, ins.address, ins.mnemonic, ins.op_str, who))
                    break
                i = code.find(want, i + 1)
    for at, text in TEXT.items():
        off = exe.off(at)
        ins = next(md.disasm(exe.d[off:off + 15], at))
        got = "%s %s" % (ins.mnemonic, ins.op_str)
        if got != text:
            raise SystemExit("%08X: %s, expected %s" % (at, got, text))
    print("51 and 54: as described; unknown loads: %d" % unknown)
    return unknown != 0


if __name__ == "__main__":
    sys.exit(main())
