"""Signed comparisons of addresses and tests of their top bit in godfather2.exe (game-bench.md §157).

    EARS_GF2_DIR=GAME python3 research/signed_addresses.py

With Large Address Aware an address can have its top bit set. The code that
could break compares addresses as signed numbers, keeps a flag in the top bit
or takes a signed remainder of an address. A linear sweep looks at every
comparison, mask and signed division whose register also serves, without a
new value in between, as the only register of a memory operand within REACH
instructions before it or after it on either path of the jump. Copies between
registers are followed. Not seen: values that are only compared (never read
through) near by, addresses kept in memory, code entered by a jump table.
"""
import collections
import sys

import capstone
from capstone.x86 import X86_OP_IMM, X86_OP_MEM, X86_OP_REG

import exe_dis

REACH = 14
MASKS = {0x7FFFFFFF, 0x80000000, 0x3FFFFFFF, 0xC0000000, 0x7FFFFFFC, 0x7FFFFFF8, 0x7FFFFFFE, 0x40000000}
SIGNED = {"l", "le", "g", "ge", "s", "ns"}
UNSIGNED = {"ja", "jae", "jb", "jbe"}
FULL = {"eax": 0, "ecx": 1, "edx": 2, "ebx": 3, "ebp": 5, "esi": 6, "edi": 7}
PART = {"ax": 0, "al": 0, "ah": 0, "cx": 1, "cl": 1, "ch": 1, "dx": 2, "dl": 2, "dh": 2}
PART.update({"bx": 3, "bl": 3, "bh": 3, "bp": 5, "si": 6, "di": 7})
FLAGS = {"cmp", "test", "sub", "and", "or", "xor", "bt", "btr", "bts"}


def signed(mnemonic):
    return any(mnemonic.startswith(p) and mnemonic[len(p):] in SIGNED for p in ("j", "cmov", "set"))


class Code:
    """Instructions as (address, mnemonic, registers read through, registers written, jump target, operands)."""

    def __init__(self):
        exe = exe_dis.Exe()
        _, start, size, raw, stored = exe.secs[0]
        md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_32)
        md.detail = True
        md.skipdata = True
        self.rows, self.index, self.copies = [], {}, {}
        for ins in md.disasm(exe.d[raw : raw + min(size, stored)], start):
            self.index[ins.address] = len(self.rows)
            self.rows.append(self.row(ins))

    def row(self, ins):
        name = ins.mnemonic
        if ins.id == 0:
            return ins.address, "data", 0, 0xFF, None, None
        through = written = 0
        ops = ins.operands
        reg = [FULL.get(ins.reg_name(o.reg)) if o.type == X86_OP_REG else None for o in ops]
        if name not in ("lea", "nop"):
            for o in ops:
                if o.type != X86_OP_MEM or o.mem.segment or o.mem.index:
                    continue
                base = FULL.get(ins.reg_name(o.mem.base)) if o.mem.base else None
                # a displacement inside the image: the register is an index of a static table
                if base is not None and not 0x400000 <= (o.mem.disp & 0xFFFFFFFF) < 0x2000000:
                    through |= 1 << base
        if name == "call":
            return ins.address, name, through, 0b111, None, None
        target = ops[0].imm if name[0] == "j" and ops and ops[0].type == X86_OP_IMM else None
        try:
            for r in ins.regs_access()[1]:
                r = ins.reg_name(r)
                number = FULL.get(r, PART.get(r))
                if number is not None:
                    written |= 1 << number
        except capstone.CsError:
            pass
        if name == "mov" and None not in reg:
            self.copies[len(self.rows)] = (reg[0], reg[1])
        info = None
        if name in FLAGS and len(ops) == 2:
            values = [r if r is not None else ("i", o.imm & 0xFFFFFFFF) if o.type == X86_OP_IMM else "m" for r, o in zip(reg, ops)]
            info = (values, f"{name} {ins.op_str}")
        return ins.address, name, through, written, target, info

    def ahead(self, k, r, left=REACH, depth=0):
        while left and k < len(self.rows):
            _, name, through, written, target, _ = self.rows[k]
            if through >> r & 1:
                return True
            if name in ("ret", "data", "int3"):
                return False
            copy = self.copies.get(k)
            if copy and copy[1] == r and depth < 2 and self.ahead(k + 1, copy[0], left - 1, depth + 1):
                return True
            if written >> r & 1:
                return False
            left -= 1
            if target is not None:
                there = self.index.get(target)
                if name == "jmp":
                    if there is None:
                        return False
                    k = there
                    continue
                if there is not None and depth < 2 and self.ahead(there, r, left, depth + 1):
                    return True
            k += 1
        return False

    def behind(self, k, r, left=REACH):
        k -= 1
        while left and k >= 0:
            _, name, through, written, _, _ = self.rows[k]
            if name in ("ret", "data", "int3", "jmp"):
                return False
            if written >> r & 1:
                copy = self.copies.get(k)
                if not copy or copy[0] != r:
                    return False
                r = copy[1]
            elif through >> r & 1:
                return True
            k -= 1
            left -= 1
        return False

    def address(self, k, r):
        return self.behind(k, r) or self.ahead(k + 1, r)


def main():
    code = Code()
    rows = code.rows
    found, count = collections.defaultdict(list), collections.Counter()
    for k, (at, name, _, _, _, info) in enumerate(rows[:-6]):
        if name == "idiv":
            cdq = next((q for q in range(k - 1, k - 4, -1) if rows[q][1] == "cdq"), None)
            if cdq is not None and code.behind(cdq, 0):
                found["signed division of an address"].append((at, "idiv"))
        if info is None:
            continue
        values, text = info
        registers = [v for v in values if isinstance(v, int)]
        number = values[1][1] if isinstance(values[1], tuple) else None
        if name in ("cmp", "test", "sub"):
            j = k + 1
            while j < k + 4 and rows[j][1] in ("mov", "lea", "movss", "push", "pop", "movzx", "movsx", "nop"):
                j += 1
            jump = rows[j][1]
            if name == "test" and values[0] != values[1]:
                continue
            known = [r for r in dict.fromkeys(registers) if (jump in UNSIGNED or signed(jump)) and code.address(k, r)]
            if not known:
                continue
            if jump in UNSIGNED:
                if len(known) == 2:
                    count["unsigned, two addresses"] += 1
                elif "m" in values:
                    count["unsigned, an address and memory"] += 1
                continue
            text = f"{text} ; {jump}"
            if number is not None and 0x401000 <= number < 0x1300000:
                found["signed, end of a static table"].append((at, text))
                continue
            limit = any(
                rows[q][5] and rows[q][1] == "cmp" and rows[q][5][0][0] == values[0] and rows[q + 1][1] in UNSIGNED
                for q in range(j + 1, j + 4)
            )
            kind = "signed, limit of an unrolled loop" if limit and number is None else "signed, other"
            found[kind].append((at, text))
        elif number is not None and registers:
            bit = number == 31 if name[0] == "b" else number in MASKS
            rest = name == "and" and 0x80000001 <= number < 0x80100000 and rows[k + 1][1] == "jns"
            if (bit or rest) and code.address(k, registers[0]):
                found["signed remainder of an address" if rest else "top bit of an address"].append((at, text))
    print(len(rows), "instructions;", dict(count))
    for kind, hits in found.items():
        print(f"{kind}: {len(hits)}")
        for at, text in hits:
            print(f"  {at:08X} {text}")


if __name__ == "__main__":
    sys.exit(main())
