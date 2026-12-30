#!/usr/bin/env python3
"""Follow the conversation manager of PC 1.0.789.0 and list every write to it.

    EARS_GF2_DIR=GAME python3 research/check_first_success.py

The word of the save chunk 25920C72 is manager+0x28. Start from every place
that can hold the manager's address: the reads of *0x01129994, the constructor
0x006F85C0, the destructor and the methods of its three method tables. Follow
the pointer through registers, stack slots and calls. Print each write with a
known offset in the manager, the reads of the word, each place where the pointer
leaves the traced code. For the iMsgFirstSuccessWith* handles see research/save_survey.py.
Exit code 1 when a write to +0x28 is found besides the constructor and the
load method.
"""
import struct
import sys

from capstone import x86

from exe_dis import Exe

GLOBAL = 0x01129994
CTOR = 0x006F85C0
WORD = 0x28
# method table -> offset of the interface in the manager, number of methods
TABLES = {0x00D609DC: (0, 1), 0x00D609CC: (4, 4), 0x00D609BC: (0x10, 4)}
GETTER = 0x0067EBA0
ARG_REGS = (x86.X86_REG_ECX,)
VOLATILE = (x86.X86_REG_EAX, x86.X86_REG_ECX, x86.X86_REG_EDX)
# Engine calls that take the pointer as an argument and are not followed.
SINKS = {
    0x00408240: "message handle", 0x00408A00: "send to all", 0x00408C70: "send to one",
    0x00408900: "subscribe", 0x004086D0: "unsubscribe", 0x004083D0: "listener destructor",
    0x00463980: "register the save chunk", 0x004639E0: "unregister the save chunk",
    0x009C8EB0: "free", 0x009C8F10: "free",
}
KNOWN = {(CTOR, WORD), (0x006F7C80, WORD)}


class Trace:
    def __init__(self, exe):
        self.exe = exe
        self.exe.md.detail = True
        self.done = set()
        self.queue = []
        self.writes = set()
        self.reads = set()
        self.escapes = set()

    def ins(self, va):
        off = self.exe.off(va)
        return next(self.exe.md.disasm(self.exe.d[off:off + 16], va, 1), None)

    def add(self, func, start, state):
        """state: tuple of (key, offset); keys are registers or ('s', stack offset)."""
        key = (start, state)
        if key not in self.done:
            self.done.add(key)
            self.queue.append((func, start, state))

    def run(self):
        while self.queue:
            func, start, state = self.queue.pop()
            self.path(func, start, state)

    def path(self, func, start, state):
        """Walk one function; states are kept per path, so nothing is merged away."""
        seen = set()
        depths = {}
        todo = [(start, 0, state)]
        while todo:
            va, esp, state = todo.pop()
            while True:
                if not state or (va, esp, state) in seen:
                    break
                seen.add((va, esp, state))
                # An indirect call hides how much stack it frees, so in a loop only
                # the depth would keep changing. Eight depths per place are enough.
                at = (va, tuple(p for p in state if not isinstance(p[0], tuple)))
                depths.setdefault(at, set()).add(esp)
                if len(depths[at]) > 8:
                    break
                i = self.ins(va)
                if i is None:
                    self.escapes.add((func, va, "undecoded"))
                    break
                regs = dict(state)
                nxt = va + i.size
                m = i.mnemonic
                ops = i.operands
                if m in ("ret", "int3"):
                    if x86.X86_REG_EAX in regs and m == "ret":
                        self.escapes.add((func, va, f"returned +{regs[x86.X86_REG_EAX]:X}"))
                    break
                if m == "call":
                    esp = self.call(func, i, regs, esp)
                elif m == "jmp":
                    if ops[0].type != x86.X86_OP_IMM:
                        table = self.jump_table(i)
                        if not table:
                            self.escapes.add((func, va, "indirect jump"))
                        for to in table:
                            todo.append((to, esp, tuple(sorted(regs.items(), key=str))))
                        break
                    nxt = ops[0].imm
                elif m.startswith("j"):
                    todo.append((ops[0].imm, esp, tuple(sorted(regs.items(), key=str))))
                else:
                    esp = self.step(func, i, regs, esp)
                state = tuple(sorted(regs.items(), key=str))
                va = nxt

    def jump_table(self, i):
        mem = i.operands[0].mem if i.operands[0].type == x86.X86_OP_MEM else None
        if not mem or mem.base or not mem.index:
            return []
        out = []
        at = mem.disp
        while True:
            to = self.exe.u32(at)
            if to is None or not i.address - 0x4000 < to < i.address + 0x4000:
                return out
            out.append(to)
            at += 4

    def value(self, op, regs, esp):
        """Offset in the manager when the operand holds its address, else None."""
        if op.type == x86.X86_OP_REG:
            return regs.get(op.reg)
        if op.type == x86.X86_OP_MEM:
            if not op.mem.base and not op.mem.index and op.mem.disp & 0xFFFFFFFF == GLOBAL:
                return 0
            if op.mem.base == x86.X86_REG_ESP and not op.mem.index:
                return regs.get(("s", esp + op.mem.disp))
        return None

    def call(self, func, i, regs, esp):
        ecx = regs.get(x86.X86_REG_ECX)
        # Pushed arguments that hold the pointer sit right above the stack pointer.
        args = {k[1] - esp: v for k, v in regs.items()
                if isinstance(k, tuple) and 0 <= k[1] - esp < 0x20}
        op = i.operands[0]
        state = {}
        if ecx is not None:
            state[x86.X86_REG_ECX] = ecx
        for off, v in args.items():
            state[("s", off + 4)] = v
        if op.type == x86.X86_OP_IMM:
            cleaned = self.cleans(op.imm)
            if state and op.imm in SINKS:
                self.escapes.add((func, i.address, f"{op.imm:08X} {SINKS[op.imm]}: "
                                  + ", ".join(f"+{v:X}" for v in state.values())))
            elif state:
                self.add(op.imm, op.imm, tuple(sorted(state.items(), key=str)))
        else:
            if state:
                self.escapes.add((func, i.address, f"indirect call {i.op_str} with "
                                  + ", ".join(f"+{v:X}" for v in state.values())))
            cleaned = 4 * len(args) if op.type == x86.X86_OP_MEM else 0
        for r in VOLATILE:
            regs.pop(r, None)
        for k in [k for k in regs if isinstance(k, tuple) and k[1] < esp + cleaned]:
            del regs[k]
        return esp + cleaned

    def cleans(self, va, depth=0):
        """Bytes of arguments removed by the callee (`ret N`)."""
        seen, todo = set(), [va]
        while todo:
            at = todo.pop()
            while at not in seen and len(seen) < 4000:
                seen.add(at)
                i = self.ins(at)
                if i is None or i.mnemonic == "int3":
                    break
                if i.mnemonic == "ret":
                    return i.operands[0].imm if i.operands else 0
                if i.mnemonic == "jmp":
                    if i.operands[0].type != x86.X86_OP_IMM:
                        todo += self.jump_table(i)
                        break
                    at = i.operands[0].imm
                    continue
                if i.mnemonic.startswith("j"):
                    todo.append(i.operands[0].imm)
                at += i.size
        return 0

    def step(self, func, i, regs, esp):
        m, ops = i.mnemonic, i.operands
        for op in ops:
            if m != "lea" and op.type == x86.X86_OP_MEM and op.access & 1 \
                    and op.mem.base in regs and not op.mem.index:
                if regs[op.mem.base] + op.mem.disp == WORD:
                    self.reads.add((func, i.address, f"{m} {i.op_str}"))
        if m == "push":
            v = self.value(ops[0], regs, esp)
            esp -= 4
            regs.pop(("s", esp), None)
            if v is not None:
                regs[("s", esp)] = v
            return esp
        if m == "pop":
            v = regs.pop(("s", esp), None)
            if ops[0].type == x86.X86_OP_REG:
                regs.pop(ops[0].reg, None)
                if v is not None:
                    regs[ops[0].reg] = v
            return esp + 4
        if ops and ops[0].type == x86.X86_OP_REG and ops[0].reg == x86.X86_REG_ESP:
            if m in ("add", "sub") and ops[1].type == x86.X86_OP_IMM:
                return esp + (ops[1].imm if m == "add" else -ops[1].imm)
            return esp
        # Writes to memory
        if ops and ops[0].type == x86.X86_OP_MEM and ops[0].access & 2:
            mem = ops[0].mem
            v = self.value(ops[1], regs, esp) if len(ops) > 1 and m == "mov" else None
            base = regs.get(mem.base) if mem.base else None
            if base is not None and not mem.index:
                self.writes.add((func, i.address, base + mem.disp, f"{m} {i.op_str}"))
            if mem.base == x86.X86_REG_ESP and not mem.index:
                regs.pop(("s", esp + mem.disp), None)
                if v is not None:
                    regs[("s", esp + mem.disp)] = v
            elif v is not None:
                self.escapes.add((func, i.address, f"stored +{v:X}: {i.op_str}"))
            return esp
        if ops and ops[0].type == x86.X86_OP_REG:
            dst = ops[0].reg
            if m == "mov":
                v = self.value(ops[1], regs, esp)
            elif m == "lea" and not ops[1].mem.index and ops[1].mem.base in regs:
                v = regs[ops[1].mem.base] + ops[1].mem.disp
            elif m in ("add", "sub") and dst in regs and ops[1].type == x86.X86_OP_IMM:
                v = regs[dst] + (ops[1].imm if m == "add" else -ops[1].imm)
            elif m in ("cmp", "test"):
                return esp
            else:
                v = None
            if ops[0].access & 2 or m in ("mov", "lea", "add", "sub"):
                regs.pop(dst, None)
                if v is not None:
                    regs[dst] = v
        return esp


def func_start(exe, va):
    """First address after the padding that precedes va."""
    off = exe.off(va)
    while exe.d[off - 1] != 0xCC:
        off -= 1
    return exe.va(off)


def main():
    exe = Exe()
    trace = Trace(exe)
    ecx = x86.X86_REG_ECX
    trace.add(CTOR, CTOR, ((ecx, 0),))
    for table, (off, count) in TABLES.items():
        for n in range(count):
            method = exe.u32(table + 4 * n)
            trace.add(method, method, ((ecx, off),))
    print("references to the manager pointer:")
    for _, at in exe.xref(GLOBAL):
        code = exe.off(at)
        start = at - 1 if exe.d[code - 1] in (0xA1, 0xA3) else at - 2
        i = trace.ins(start)
        stores = i.operands[0].type == x86.X86_OP_MEM
        print(f"  {i.address:08X} {i.mnemonic} {i.op_str}")
        if not stores:
            trace.add(func_start(exe, start), i.address + i.size, ((i.operands[0].reg, 0),))
    print("references to the getter:", [f"{a:08X}" for _, a in exe.xref(GETTER)] or "none")
    trace.run()
    print(f"functions followed: {len({f for f, _ in trace.done})}")
    print("writes with a known offset in the manager:")
    bad = False
    for func, at, off, text in sorted(trace.writes, key=lambda w: (w[2], w[1])):
        mark = ""
        if off <= WORD < off + 4:
            mark = "  <- the word"
            bad |= (func, WORD) not in KNOWN
        print(f"  +{off:02X} {at:08X} (in {func:08X}) {text}{mark}")
    print("reads of the word:")
    for func, at, text in sorted(trace.reads):
        print(f"  {at:08X} (in {func:08X}) {text}")
    print("the pointer leaves the traced code:")
    for func, at, why in sorted(trace.escapes):
        print(f"  {at:08X} (in {func:08X}) {why}")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
