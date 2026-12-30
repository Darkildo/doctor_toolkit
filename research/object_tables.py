#!/usr/bin/env python3
"""Method table of the objects of every SimGroup class of godfather2.exe
(PC 1.0.789.0): data/gf2/object_tables.tsv.

Usage:
    EARS_GF2_DIR=<game dir> object_tables.py > data/gf2/object_tables.tsv

The executable has no RTTI for these classes, and an object does not hold the
hash of its class, but its first word is the method table of that class. How
the table is found:

1. a class is registered in 0x00688AF0 or 0x00829B00 with `0x004833A0(hash, name,
   factory, size)`: the four pushes before the call;
2. the factory allocates the object and calls the constructor (or has it
   inline); a constructor runs the one of the base class first and then
   stores its own table, so the last table stored at the start of the object
   is the one of the class. The object has other tables too, of the interfaces
   inside it (the listener at `+0x3C`…): a register that points to one of
   those is told from one that points to the object.

`ChaseManager` is registered with the factory of `Base`: its objects have the
table of `Base`, and the table is written once, for `Base`.

Needs `capstone`.
"""
import struct
import sys

import capstone
from capstone import x86

from exe_dis import Exe

TEXT = (0x401000, 0xD5435A)
DATA = (0xD55000, 0xE50000)
REGISTRATIONS = ((0x688AF0, 0x68AB48), (0x829B00, 0x829B48))
# Items have no registration of that kind: 0x00855D40 picks one of three
# factories by the hash of the class.
ITEMS = (
    (0x4ECFBE13, "Item", 0x851630, 0),
    (0x332D5A20, "Gun", 0x8517C0, 0),
    (0xF26FB813, "ThrowableItem", 0x8518B0, 0),
)
REGISTER = 0x4833A0
ALLOCATORS = (0x43B910, 0x43B980, 0x9C8E50, 0x9C8E80)


class Reader:
    def __init__(self):
        self.exe = Exe()
        self.md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_32)
        self.md.detail = True

    def code(self, start, size):
        # The image is mapped as it lies in the file.
        return self.md.disasm(self.exe.d[start - 0x400000 : start - 0x400000 + size], start)

    def function(self, start, limit=6000):
        out, far = [], start
        for i in self.code(start, limit):
            if i.id == x86.X86_INS_INT3:
                break
            out.append(i)
            if i.group(capstone.CS_GRP_JUMP) and i.operands[0].type == x86.X86_OP_IMM:
                to = i.operands[0].imm
                if start <= to < start + limit:
                    far = max(far, to)
            if i.id in (x86.X86_INS_RET, x86.X86_INS_JMP) and i.address >= far:
                break
        return out

    def is_table(self, at, methods):
        return DATA[0] <= at < DATA[1] and all(
            TEXT[0] <= self.exe.u32(at + 4 * k) < TEXT[1] for k in range(methods)
        )

    def factory(self, at):
        """The factory itself and where in the memory it allocates the object
        begins: a few classes have an interface before the part every class
        shares."""
        body = self.function(at)
        while len(body) == 1 and body[0].id == x86.X86_INS_JMP:
            at = body[0].operands[0].imm
            body = self.function(at)
        begin = 0
        for i in body:
            if i.id == x86.X86_INS_ADD and i.operands[0].type == x86.X86_OP_REG:
                if i.operands[0].reg == x86.X86_REG_EAX:
                    begin = i.operands[1].imm
        return at, begin

    def table(self, function, methods, begin, held=(), depth=0):
        """The last table stored `begin` bytes into the object. `held`: the
        registers that point into it when the function is entered, with how
        far from its start."""
        held, last, calls = dict(held), None, []
        for i in self.function(function):
            ops = i.operands
            if i.id == x86.X86_INS_MOV and ops[0].type == x86.X86_OP_MEM:
                to = ops[0].mem
                if (
                    ops[1].type == x86.X86_OP_IMM
                    and to.base in held
                    and held[to.base] + to.disp == begin
                    and not to.index
                    and self.is_table(ops[1].imm & 0xFFFFFFFF, methods)
                ):
                    last = ops[1].imm & 0xFFFFFFFF
                continue
            if i.id in (x86.X86_INS_CALL, x86.X86_INS_JMP) and ops[0].type == x86.X86_OP_IMM:
                to = ops[0].imm
                if to in ALLOCATORS:
                    if not held:
                        held = {x86.X86_REG_EAX: 0}
                    continue
                if TEXT[0] <= to < TEXT[1] and held and not self.is_own(function, to):
                    calls.append((to, dict(held)))
            if i.id == x86.X86_INS_CALL:
                # A constructor returns its object.
                returned = held.get(x86.X86_REG_ECX)
                for scratch in (x86.X86_REG_EAX, x86.X86_REG_ECX, x86.X86_REG_EDX):
                    held.pop(scratch, None)
                if returned is not None:
                    held[x86.X86_REG_EAX] = returned
            elif i.id == x86.X86_INS_MOV and ops[1].type == x86.X86_OP_REG and ops[1].reg in held:
                held[ops[0].reg] = held[ops[1].reg]
            elif i.id == x86.X86_INS_LEA and ops[1].mem.base in held and not ops[1].mem.index:
                held[ops[0].reg] = held[ops[1].mem.base] + ops[1].mem.disp
            elif ops and ops[0].type == x86.X86_OP_REG and ops[0].access & capstone.CS_AC_WRITE:
                held.pop(ops[0].reg, None)
        if last or depth == 3:
            return last
        for to, given in calls:
            found = self.table(to, methods, begin, given, depth + 1)
            if found:
                return found
        return None

    @staticmethod
    def is_own(function, to):
        return function <= to < function + 0x200

    def classes(self):
        """(hash, name, factory, size) of every registration."""
        for start, end in REGISTRATIONS:
            pushed = []
            for i in self.code(start, end - start):
                if i.id == x86.X86_INS_PUSH and i.operands[0].type == x86.X86_OP_IMM:
                    pushed.append(i.operands[0].imm & 0xFFFFFFFF)
                elif i.id == x86.X86_INS_CALL:
                    if i.operands[0].type == x86.X86_OP_IMM and i.operands[0].imm == REGISTER:
                        size, factory, name, key = pushed[-4:]
                        yield key, self.exe.cstr(name), factory, size
                    pushed = []
        yield from ITEMS


def main():
    r = Reader()
    tables = {}
    for key, name, factory, _size in r.classes():
        # Three classes have a table of three methods; tables that short belong
        # to members of other objects as well, so they are the second choice.
        at, begin = r.factory(factory)
        table = r.table(at, 5, begin) or r.table(at, 3, begin)
        if table is None:
            print(f"no table: {name}", file=sys.stderr)
        elif table in tables:
            print(f"{name}: the table of {tables[table]}", file=sys.stderr)
        else:
            tables[table] = name
    print("# Method tables of the objects of SimGroup classes (PC 1.0.789.0).")
    print("# Generated by research/object_tables.py; do not edit.")
    print("# table<TAB>class")
    for table in sorted(tables):
        print(f"{table:08X}\t{tables[table]}")


if __name__ == "__main__":
    main()
