#!/usr/bin/env python3
"""Lists every place of godfather2.exe (PC 1.0.789.0) that puts a message on
the bus, and writes data/gf2/bus_sites.tsv.

Usage:
    EARS_GF2_DIR=<game dir> bus_sites.py build > data/gf2/bus_sites.tsv
    EARS_GF2_DIR=<game dir> bus_sites.py check data/gf2/bus_sites.tsv
    EARS_GF2_DIR=<game dir> bus_sites.py stats

Needs the `capstone` disassembler (`pip install capstone`); the executable is
read from the game directory and is never written.

What is collected (see docs/analysis/message-bus.md):

* `name`    a message variable of engine code gets its name:
            `0x408240(variable, "name")` or
            `0x408260(variable, 0x4DAFD0("name"))`, including six calls
            where the compiler inlined the hash loop. Object fields also
            get literal names through 0x408980 and 0x4089B0;
* `listen`  engine code subscribes a listener to a message:
            `0x408900(listener, variable, flags)`, `0x408680(variable)`,
            `0x4086B0(variable, priority)` and
            `0x407E60(listener, variable)` for a variable that has its hash,
            `0x4089B0(variable, "name")` and `0x473EC0` that also name it, and
            the common tail `0x4084D0(variable, flags)`;
* `send`    broadcast `0x408A00(message, force)` and its wrappers
            `0x402050(variable, force)` (no data), `0x45C400(variable, data, force)`,
            stream events 0x402F40, object references 0x7FFF40 and
            menu choices 0x929A20;
* `direct`  delivery to one listener: `0x408BF0(message, listener, force)`,
            `0x408B80(variable, listener, force)` (no data),
            `0x408C70(variable, listener, force)` (no data, skips null listeners),
            `0x408BB0(variable, listener, data, force)`;
* `delayed` the delayed queue `0x440590(variable, listener, seconds, data,
            flags)` and its wrapper `0x4760D0`.

Each call is read by a symbolic pass over the instructions that precede it
(after the last return or jump elsewhere; every way through the forward jumps
in between is followed): which variable the hash comes from and what is stored
in the data word. A value the pass cannot follow is `?`; nothing is guessed.
A call that sends one of several messages has a row for each. A few checked
branches outside the symbolic window are resolved by Sites.add for this exact
executable (verified by SHA256). New name and listen rows use "-" for unused columns.

Columns (tab-separated): kind, site, function, call, message, data, force.
For `name` rows the data column holds the variable. `message` is a name,
`[obj+0x..]` (a variable inside an object: a SimGroup attribute or a member), `var:0x…` (a global variable without a name) or `?`.
`data` is `none` (zero), `obj:0x…` (a data object identified by the
address of its method table; `data/gf2/messages.toml` names them), `reg`,
`mem`, `?`. `function` is the nearest 16-byte aligned address preceded by
padding or a return; it is a guide for reading, not a proven function start.
"""
import collections
import hashlib
import os
import re
import struct
import sys

SHA256 = "31f579a80cfd14f42c0379bbfa5b5b7f151bb06ec5163593023ab5002b1f1286"

# call target -> index of the argument that is the message variable
LISTEN = {0x408900: 1, 0x4089B0: 0, 0x473EC0: 0, 0x408980: 0, 0x408680: 0, 0x4086B0: 0, 0x407E60: 1, 0x4084D0: 0}
SEND = 0x408A00
HASH = 0x4DAFD0  # sdbm(lower(name))
INTERN = 0x408260  # (variable, hash): the variable gets the hash
# target -> (kind, argument layout)
WRAPPERS = {
    0x402050: ("send", {"var": 0, "force": 1, "nodata": True}),
    0x45C400: ("send", {"var": 0, "data": 1, "force": 2}),
    0x408BF0: ("direct", {"msg": 0, "force": 2}),
    0x408B80: ("direct", {"var": 0, "force": 2, "nodata": True}),
    0x408C70: ("direct", {"var": 0, "force": 2, "nodata": True}),
    0x408BB0: ("direct", {"var": 0, "data": 2, "force": 3}),
    0x440590: ("delayed", {"var": 0, "data": 3}),
    0x4760D0: ("delayed", {"var": 0, "data": 2}),
}

REG = {"eax", "ebx", "ecx", "edx", "esi", "edi", "ebp"}
SUB = {"al": "eax", "bl": "ebx", "cl": "ecx", "dl": "edx", "ax": "eax", "bx": "ebx",
       "cx": "ecx", "dx": "edx", "si": "esi", "di": "edi", "ah": "eax", "bh": "ebx",
       "ch": "ecx", "dh": "edx"}


def sdbm_lower(name):
    h = 0
    for c in name.lower().encode():
        h = (h * 65599 + c) & 0xFFFFFFFF
    return h


class Exe:
    def __init__(self, path):
        self.d = open(path, "rb").read()
        if hashlib.sha256(self.d).hexdigest() != SHA256:
            sys.exit("godfather2.exe is not edition 1.0.789.0")
        d = self.d
        pe = struct.unpack_from("<I", d, 0x3C)[0]
        nsec = struct.unpack_from("<H", d, pe + 6)[0]
        opt = struct.unpack_from("<H", d, pe + 20)[0]
        base = struct.unpack_from("<I", d, pe + 24 + 28)[0]
        self.secs = []
        o = pe + 24 + opt
        for _ in range(nsec):
            name = d[o:o + 8].rstrip(b"\0").decode()
            vs, va, rs, ro = struct.unpack_from("<IIII", d, o + 8)
            self.secs.append((name, base + va, vs, ro, rs))
            o += 40
        t = next(s for s in self.secs if s[0] == ".text")
        self.tb = t[1]
        self.code = d[t[3]:t[3] + t[4]]
        import capstone
        self.md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_32)

    def off(self, va):
        for _, a, _, ro, rs in self.secs:
            if a <= va < a + rs:
                return ro + va - a
        return None

    def cstr(self, va):
        o = self.off(va)
        if o is None:
            return None
        e = self.d.find(b"\0", o, o + 200)
        if e <= o:
            return None
        s = self.d[o:e]
        if not all(32 <= c < 127 for c in s):
            return None
        return s.decode()

    def expect(self, va, pattern):
        """Check instructions at a manually traced branch of this edition."""
        raw = bytes.fromhex(pattern)
        off = self.off(va)
        if off is None or self.d[off:off + len(raw)] != raw:
            sys.exit("unexpected instruction at %#x" % va)

    def global_at(self, va, opcode):
        """Absolute memory operand of MOV or CMP."""
        self.expect(va, opcode)
        return struct.unpack_from("<I", self.d, self.off(va) + len(bytes.fromhex(opcode)))[0]

    def tree_variables(self):
        # EBP is the original switch key. Decode both levels of the
        # jump table, including the upper bound and the default branch.
        self.expect(0x6EC04D, "8b 6c 24 4c 83 fd 5b 0f 87 e2 05 00 00")
        self.expect(0x6EC05A, "0f b6 8d dc c6 6e 00 ff 24 8d 48 c6 6e 00")
        keys = []
        for key in range(0x5C):
            arm = self.d[self.off(0x6EC6DC + key)]
            dest = struct.unpack_from("<I", self.d, self.off(0x6EC648 + 4 * arm))[0]
            if dest == 0x6EC5A9:
                keys.append(key)
        if keys != list(range(0x52, 0x5A)):
            sys.exit("unexpected tree message switch keys")
        # Call 0x45CA00, load [esp + 4*ebp - 0x124], push zero,
        # pointer to the data, then the selected message variable.
        self.expect(0x6EC606, "e8 f5 03 d7 ff 8b 94 ac dc fe ff ff 6a 00 8d 4c 24 1c 51 52")
        for i, key in enumerate(keys):
            slot = 4 * key - 0x124
            # MOV dword ptr [esp + slot], variable
            yield self.global_at(0x6EC5B6 + 8 * i, "c7 44 24 %02x" % slot)

    def conversation_variables(self):
        # EDI is the NPC argument, EBX stays zero across the calls.
        # Test NPC+0x1F98 bits 5,4,2,8,3,10 in order. Bit 8 uses
        # the merchant arm only if 0x71FA50 returns false.
        self.expect(0x7CC1F0, "83 ec 0c 53 56 57 8b 7c 24 1c 33 db")
        self.expect(0x7CC278, "8b 87 98 1f 00 00 8b d0 c1 ea 05 83 c4 08 f6 c2 01 74 07")
        self.expect(0x7CC290, "eb 5b 8b c8 c1 e9 04 f6 c1 01 74 07")
        self.expect(0x7CC2A1, "eb 4a 8b d0 c1 ea 02 f6 c2 01 74 07")
        self.expect(0x7CC2B2, "eb 39 c1 e8 08 a8 01 74 0f 8b 8f 24 21 00 00 "
                    "e8 8a 37 f5 ff 84 c0 74 e3 8b 87 98 1f 00 00 8b c8 c1 e9 03 f6 c1 01 74 07")
        self.expect(0x7CC2DF, "eb 0c c1 e8 0a a8 01 74 21")
        # EAX holds a variable address. Read the hash and send without data.
        self.expect(0x7CC2ED, "8b 10 8d 44 24 0c 53 50 89 54 24 14 89 5c 24 18 "
                    "88 5c 24 1c e8 fa c6 c3 ff")
        return [self.global_at(va, "b8") for va in
                (0x7CC28B, 0x7CC29C, 0x7CC2AD, 0x7CC2DA, 0x7CC2E8)]

    def forwarded_variable(self, branch, helper):
        # 0x791C30 passes the incoming message in EDI to a helper
        # only when [edi] matches the variable in the comparison.
        self.expect(0x791C3E, "8b 07")
        var = self.global_at(branch, "3b 05")
        self.expect(branch + 6, "75 0e 57 8d 4e c4 e8")
        if self.calls(helper) != [branch + 12]:
            sys.exit("unexpected callers of %#x" % helper)
        return var

    def calls(self, target):
        out = []
        i = 0
        code = self.code
        while True:
            i = code.find(b"\xe8", i)
            if i < 0:
                break
            if i + 5 <= len(code) and self.tb + i + 5 + struct.unpack_from("<i", code, i + 1)[0] == target:
                out.append(self.tb + i)
            i += 1
        return out

    def function(self, site):
        """Nearest aligned address before `site` that follows padding or a return."""
        # 0x8A5B6F is the low byte of push 0x112EBCC, not padding.
        # 0x47F1E0 is a loop in the StreamSet constructor.
        if 0x8A5B10 <= site < 0x8A5BEC:
            return 0x8A5B10
        # 0x40ECF0 is just after the call that hashes iMsgPausedTick.
        if site in (0x40ECF6, 0x40ED0B):
            return 0x40EC50
        # Aligned bytes in the middle of instructions, or paths past
        # earlier returns. These entries cover the setup of the arguments.
        if site == 0x7AD7B0:
            return 0x7AD250
        if site == 0x88ED24:
            return 0x88E980
        if site in (0x8E5268, 0x8E52DA, 0x8E5303):
            return 0x8E5140
        if 0x961918 <= site <= 0x9619F2:
            return 0x961840
        if site in (0x47F265, 0x47F29B):
            return 0x47F180
        code = self.code
        a = (site - self.tb) & ~0xF
        low = max(a - 0x3000, 0)
        while a > low:
            if code[a - 1] in (0xCC, 0xC3, 0x90) or (code[a - 3] == 0xC2 and code[a - 1] == 0):
                at = 0
                for at, _, _, _ in self.md.disasm_lite(code[a:site - self.tb + 5], self.tb + a):
                    if at >= site:
                        break
                if at == site:
                    return self.tb + a
            a -= 16
        return 0

    def constructed(self, ctor):
        """The method table a constructor stores into its object, if it is
        plainly visible in its first instructions."""
        o = ctor - self.tb
        for i in self.md.disasm(self.code[o:o + 64], ctor):
            if i.mnemonic in ("ret", "call", "jmp"):
                break
            m = re.match(r"dword ptr \[e[a-z][a-z]\], (0x[0-9a-f]+)$", i.op_str)
            if i.mnemonic == "mov" and m:
                return ("imm", int(m.group(1), 16))
        return None

    def zero_registers(self, start, end):
        """Callee-saved registers that the function only ever clears before
        `end` (`xor r, r`): the usual way the game keeps a zero at hand."""
        state = {}
        for _, _, mn, ops in self.md.disasm_lite(self.code[start - self.tb:end - self.tb], start):
            parts = [x.strip() for x in ops.split(",")]
            r = parts[0]
            r = SUB.get(r, r)
            if r not in ("ebx", "esi", "edi", "ebp") or mn in ("push", "pop", "cmp", "test"):
                continue
            cleared = mn == "xor" and len(parts) == 2 and parts[0] == parts[1]
            state[r] = cleared and state.get(r, True)
        return {r for r, ok in state.items() if ok}

    def before(self, site, start, count=48):
        # Only the tail is needed: find where it starts with the cheap pass.
        starts = [at for at, _, _, _ in self.md.disasm_lite(self.code[start - self.tb:site - self.tb], start)]
        if not starts:
            return []
        tail = starts[-count] if len(starts) > count else starts[0]
        ins = list(self.md.disasm(self.code[tail - self.tb:site - self.tb], tail))
        if not ins or ins[-1].address + ins[-1].size != site:
            return []
        cut = 0
        for j, i in enumerate(ins):
            if i.mnemonic in ("ret", "int3"):
                cut = j + 1
            elif i.mnemonic == "jmp":
                # A jump over an `else` branch that ends before the call stays:
                # the pass forgets what the two branches wrote.
                t = num(i.op_str)
                if t is None or not i.address < t <= site:
                    cut = j + 1
        return ins[cut:]


def num(s):
    try:
        return int(s.strip(), 0)
    except ValueError:
        return None


def memop(s):
    m = re.match(r"(?:dword|word|byte) ptr \[(.*)\]$", s.strip())
    return m.group(1) if m else None


def espoff(e):
    if e == "esp":
        return 0
    m = re.match(r"esp \+ (0x[0-9a-f]+|\d+)$", e)
    return int(m.group(1), 0) if m else None


def simulate(ins, zero=()):
    """Straight-line pass: registers, stack slots (by offset from the entry
    stack pointer) and the stack pointer at the end; None when the stack
    pointer is lost. `zero` — registers known to hold 0 on entry."""
    regs, st, sp = {r: ("imm", 0) for r in zero}, {}, 0

    def val(o):
        o = o.strip()
        if o in REG:
            return regs.get(o, ("reg", o))
        if o in SUB:
            v = regs.get(SUB[o])
            return v if v == ("imm", 0) else ("?",)
        n = num(o)
        if n is not None:
            return ("imm", n & 0xFFFFFFFF)
        m = memop(o)
        if m is not None:
            n = num(m)
            if n is not None:
                return ("glob", n)
            e = espoff(m)
            if e is not None:
                return st.get(sp + e, ("?",))
            mm = re.match(r"(e[a-z][a-z])(?: \+ (0x[0-9a-f]+|\d+))?$", m)
            if mm:
                base = regs.get(mm.group(1), ("reg", mm.group(1)))
                return ("mem", base, int(mm.group(2) or "0", 0))
            return ("mem", ("?",), 0)
        return ("?",)

    for i in ins:
        mn = i.mnemonic
        ops = [x.strip() for x in i.op_str.split(",")] if i.op_str else []
        if mn == "jmp":
            pass
        elif mn == "push":
            sp -= 4
            st[sp] = val(ops[0])
        elif mn == "pop":
            if ops[0] in REG:
                regs[ops[0]] = st.get(sp, ("?",))
            sp += 4
        elif mn in ("mov", "movzx", "movsx"):
            d, s = ops
            v = val(s) if mn == "mov" else ("?",)
            if d in REG:
                regs[d] = v
            elif d in SUB:
                regs[SUB[d]] = ("?",)
            else:
                m = memop(d)
                e = espoff(m) if m else None
                if e is not None:
                    st[sp + e] = v
        elif mn == "lea":
            d, s = ops
            m = s[1:-1]
            e = espoff(m)
            if e is not None:
                regs[d] = ("lea", sp + e)
            else:
                mm = re.match(r"(e[a-z][a-z])(?: \+ (0x[0-9a-f]+|\d+))?$", m)
                n = num(m)
                if mm:
                    regs[d] = ("addr", regs.get(mm.group(1), ("reg", mm.group(1))), int(mm.group(2) or "0", 0))
                elif n is not None:
                    regs[d] = ("imm", n)
                else:
                    regs[d] = ("?",)
        elif mn == "xor" and len(ops) == 2 and ops[0] == ops[1] and ops[0] in REG:
            regs[ops[0]] = ("imm", 0)
        elif mn in ("add", "sub") and ops[0] == "esp":
            n = num(ops[1])
            if n is None:
                return None
            sp += n if mn == "add" else -n
        elif mn == "call":
            target = num(ops[0])
            hashed = st.get(sp) if target == HASH else None
            this = regs.get("ecx")
            if target is not None and this and this[0] == "lea" and this[1] not in st:
                # A constructor of an object on the stack.
                st[this[1]] = ("ctor", target)
            for r in ("eax", "ecx", "edx"):
                regs[r] = ("?",)
            if hashed and hashed[0] in ("imm", "glob"):
                regs["eax"] = ("hash", hashed)
        elif mn in ("fstp", "fst", "fistp", "movss", "movaps", "movups", "movq", "movd"):
            m = memop(ops[0]) if ops else None
            if m is None and ops:
                mm = re.match(r"(?:xmmword|qword) ptr \[(.*)\]$", ops[0])
                m = mm.group(1) if mm else None
            e = espoff(m) if m else None
            if e is not None:
                st[sp + e] = ("?",)
            elif ops and ops[0] in REG:
                regs[ops[0]] = ("?",)
        elif ops and ops[0] in REG and mn not in ("cmp", "test"):
            regs[ops[0]] = ("?",)
        elif ops and ops[0] in SUB and mn not in ("cmp", "test"):
            regs[SUB[ops[0]]] = ("?",)
        elif ops and mn not in ("cmp", "test", "jmp") and not mn.startswith("j"):
            m = memop(ops[0])
            e = espoff(m) if m else None
            if e is not None:
                st[sp + e] = ("?",)
    return regs, st, sp


def paths(ins, site, limit=32):
    """Ways through the instructions before a call: a jump forward to a place
    before the call is followed, a conditional one is both taken and not."""
    index = {i.address: j for j, i in enumerate(ins)}
    index[site] = len(ins)
    out = []
    stack = [(0, [])]
    while stack and len(out) < limit:
        j, path = stack.pop()
        while j < len(ins):
            i = ins[j]
            t = num(i.op_str) if i.mnemonic.startswith("j") else None
            forward = t is not None and i.address < t <= site and t in index
            if i.mnemonic == "jmp":
                if not forward:
                    path = None
                    break
                j = index[t]
                continue
            if forward:
                stack.append((index[t], list(path)))
            path.append(i)
            j += 1
        if path is not None:
            out.append(path)
    return out


class Sites:
    def __init__(self, exe):
        self.exe = exe
        self.names = {}  # variable -> name
        self.rows = []
        self.fields = {}  # call naming an object field -> (offset expression, name)
        self.checked_names = set()  # names recovered outside the original pass

    def states(self, site):
        """The function of a call and the state before it on every way to it."""
        fn = self.exe.function(site)
        ins = self.exe.before(site, fn) if fn else []
        zero = self.exe.zero_registers(fn, ins[0].address) if ins else set()
        out = []
        for path in paths(ins, site) if ins else []:
            r = simulate(path, zero)
            if r:
                out.append(r)
        return fn, out

    def inline_name(self, site, fn, load):
        # The six checked loops on PC 1.0.789.0 load a literal in ECX or
        # EDX, fold A..Z and accumulate h*65599+c in the other register.
        # The usual forward pass loses this value at the backward branch.
        code = self.exe.code
        start, end = load - self.exe.tb, site - self.exe.tb
        assert code[start] in (0xB9, 0xBA)  # mov ecx/edx, name
        name = struct.unpack_from("<I", code, start + 1)[0]
        assert struct.pack("<I", 65599) in code[start:end]
        assert code[end - 6:end - 4] == (b"\x52\x68" if code[start] == 0xB9 else b"\x51\x68")
        var = struct.unpack_from("<I", code, end - 4)[0]
        if not self.named(site, fn, INTERN, ("imm", var), ("hash", ("imm", name)), checked=True):
            sys.exit("unreadable message name at %#x" % load)

    def collect_names(self):
        exe = self.exe
        inline = {  # call of 0x408260 -> load of the string
            0x40F635: 0x40F5FF, 0x40F6B7: 0x40F689,  # controller
            0x40F739: 0x40F70B, 0x40F775: 0x40F741,  # input focus
            0x47F265: 0x47F239, 0x47F29B: 0x47F26D,  # StreamSet
        }
        for target in (0x408240, 0x408980, 0x4089B0, 0x473EC0, INTERN):
            for site in exe.calls(target):
                fn, states = self.states(site)
                if target == INTERN and site in inline:
                    self.inline_name(site, fn, inline[site])
                    continue
                for _, st, sp in states:
                    if self.named(site, fn, target, st.get(sp), st.get(sp + 4)):
                        break

    def named(self, site, fn, target, var, name, checked=False):
        exe = self.exe
        if not var or not name:
            return False
        if target == INTERN:
            if name[0] != "hash":
                return False
            name = name[1]
        s = None
        if name[0] == "imm":
            s = exe.cstr(name[1])
        elif name[0] == "glob":
            # A table of names in .data: a pointer to the string.
            o = exe.off(name[1])
            if o is not None:
                s = exe.cstr(struct.unpack_from("<I", exe.d, o)[0])
        if not s:
            return False
        if var[0] == "imm":
            old = self.names.setdefault(var[1], s)
            if old.lower() != s.lower():
                sys.exit("variable %#x is named `%s` and `%s`" % (var[1], old, s))
        if target in (0x408980, 0x4089B0):
            self.fields[site] = (self.variable_of(var, False), s)
        if target in (0x408240, INTERN, 0x408980, 0x4089B0):
            if checked or site == 0x40ECF6 or 0x8A5B82 <= site <= 0x8A5BDF:
                self.checked_names.add(s)
            new_row = s in self.checked_names or site in self.fields or site == 0x40ED0B
            self.rows.append(("name", site, fn, target, s, self.variable_of(var, False),
                              "-" if new_row else ""))
        return True

    def message_of(self, v):
        """A value that is a hash (loaded from a variable) -> message column."""
        if v is None:
            return "?"
        if v[0] == "glob":
            return self.names.get(v[1], "var:0x%08X" % v[1])
        if v[0] == "mem":
            return "[obj+0x%X]" % v[2] if v[1][0] in ("reg", "addr") else "[obj]"
        if v[0] == "imm":
            return "hash:0x%08X" % v[1]
        return "?"

    def variable_of(self, v, named=True):
        """A value that is the address of a variable -> message column."""
        if v is None:
            return "?"
        if v[0] == "imm":
            return (named and self.names.get(v[1])) or "var:0x%08X" % v[1]
        if v[0] == "addr":
            return "[obj+0x%X]" % v[2]
        if v[0] == "reg":
            return "[obj+0x0]"
        return "?"

    def data_of(self, v, st):
        if v is None:
            return "?"
        if v[0] == "imm":
            return "none" if v[1] == 0 else "?"
        if v[0] == "lea":
            first = st.get(v[1])
            if first and first[0] == "ctor":
                first = self.exe.constructed(first[1])
            if first and first[0] == "imm" and 0xD55000 <= first[1] < 0xE50000:
                return "obj:0x%08X" % first[1]
            return "obj:?"
        if v[0] == "reg":
            return "reg"
        if v[0] == "mem":
            return "mem"
        return "?"

    @staticmethod
    def force_of(v):
        if v is None:
            return "?"
        if v[0] == "imm":
            return str(v[1] & 0xFF)
        return "?"

    def collect(self):
        exe = self.exe
        self.collect_names()
        for target, arg in LISTEN.items():
            if target == 0x408980:
                continue
            for site in exe.calls(target):
                fn, states = self.states(site)
                found = {self.variable_of(st.get(sp + 4 * arg)) for _, st, sp in states}
                self.add("listen", site, fn, target, {(m, "", "") for m in found})
        for site in exe.calls(SEND):
            fn, states = self.states(site)
            found = set()
            for _, st, sp in states:
                msg = data = "?"
                m = st.get(sp)
                force = self.force_of(st.get(sp + 4))
                if m and m[0] == "lea":
                    msg = self.message_of(st.get(m[1]))
                    data = self.data_of(st.get(m[1] + 4), st)
                found.add((msg, data, force))
            self.add("send", site, fn, SEND, found)
        # 0x402050 dereferences the first argument, stores 0 in the
        # data and flag slots and forwards the second argument as force.
        exe.expect(0x402050, "83 ec 0c 8b 44 24 10 8b 08 8b 54 24 14 33 c0 "
                   "89 44 24 04 88 44 24 08 52 8d 44 24 04 50 89 4c 24 08 "
                   "e8 8a 69 00 00 83 c4 14 c3")
        # No data word. The null-listener branch in 0x408C70 skips the
        # inner direct delivery at 0x408C9A and goes to the epilogue.
        exe.expect(0x408C70, "8b 44 24 08 33 c9 83 ec 0c 3b c1 74 25")
        exe.expect(0x408C83, "89 4c 24 04")
        exe.expect(0x408C9A, "e8 51 ff ff ff 83 c4 0c 83 c4 0c c3")
        for target, (kind, lay) in WRAPPERS.items():
            for site in exe.calls(target):
                if target == 0x408C70 and site in (0x7F79F7, 0x7F7A37):
                    # These calls only occur on the null arm. With a null
                    # listener 0x408C70 returns before the call to 0x408BF0.
                    exe.expect(site - 9, "33 c0 50 50 68")
                    continue
                fn, states = self.states(site)
                found = set()
                for _, st, sp in states:
                    msg = data = force = "?"
                    if "msg" in lay:
                        m = st.get(sp + 4 * lay["msg"])
                        if m and m[0] == "lea":
                            msg = self.message_of(st.get(m[1]))
                            data = self.data_of(st.get(m[1] + 4), st)
                    else:
                        msg = self.variable_of(st.get(sp + 4 * lay["var"]))
                        if lay.get("nodata"):
                            data = "none"
                        else:
                            data = self.data_of(st.get(sp + 4 * lay["data"]), st)
                    if "force" in lay:
                        force = self.force_of(st.get(sp + 4 * lay["force"]))
                    found.add((msg, data, force))
                self.add(kind, site, fn, target, found)
        self.other_broadcasts()
        order = {"name": 0, "listen": 1, "send": 2, "direct": 3, "delayed": 4}
        self.rows.sort(key=lambda r: (order[r[0]], r[1], r[4:]))

    def add(self, kind, site, fn, target, found):
        """One row per different reading of a call; a way the pass could not
        follow is dropped when another way names the message."""
        # Branches ending in a shared call, early returns and EBP-based locals
        # can hide the name or data. Read the actual message variables, not
        # strings copied from a previous build of the table.
        if kind == "listen":
            found = {(msg, "-", "-") if target == 0x4086B0 or msg in self.checked_names
                     else (msg, data, force) for msg, data, force in found}
        if site in (0x40EBD5, 0x40EC07, 0x40EC18):
            # 0x40E940 switches the three message cells as a group.
            # Only the middle one carries the old tick number (0x40EBDF).
            running, paused = {
                0x40EBD5: (0x12069F4, 0x12069BC),
                0x40EC07: (0x12069C4, 0x12069B4),
                0x40EC18: (0x12069D4, 0x12069EC),
            }[site]
            data = "mem" if site == 0x40EC07 else "none"
            found = {(self.names[v], data, "0") for v in (running, paused)}
        elif target == 0x4089B0 and site in self.fields:
            # This wrapper also subscribes the listener to the new name.
            found = {(self.fields[site][1], "-", "-")}
        elif site in (0x926243, 0x925F8D, 0x926055):
            # Credits screen (vtable 0xD87778). Offsets are local to
            # this class. Never infer a name from an offset alone.
            setter = {0x926243: 0x92620E, 0x925F8D: 0x926230, 0x926055: 0x92621F}[site]
            field, name = self.fields[setter]
            if {m for m, _, _ in found} != {field}:
                sys.exit("unexpected credits field at %#x" % site)
            found = {(name, "-", "-")} if kind == "listen" else {(name, "none", "0")}
        elif site in (0x40E4EF, 0x40E532):
            # EDI supplies both data and force. It is zero from 0x40E201
            # or reset at 0x40E3CB after temporary use. See render_commands.py.
            var = 0x1206978 if site == 0x40E4EF else 0x1206968
            if {m for m, _, _ in found} != {self.names[var]}:
                sys.exit("unexpected frame message at %#x" % site)
            found = {(self.names[var], "none", "0")}
        elif site == 0x40F9AB:
            # Lost input focus. The other branch returned, but ECX is
            # still zero from 0x40F95F for both data and force.
            found = {(self.names[0x1206A08], "none", "0")}
        elif site == 0x8A6A2B:
            # 0x8A6A1A constructs a BasePtrMsgData for the local player.
            found = {(self.names[0x112EBEC], "obj:0x00E31E2C", "0")}
        elif site == 0x4C1FF8:
            # 0x4C1F7B jumps past the other push (0x4C1FF3). Both paths
            # call 0x45CA00 with the touched entity before the direct send.
            found = {(self.names[v], "obj:0x00E31E2C", "0") for v in (0x12180F0, 0x12180F8)}
        elif site in (0x4C1FB8, 0x4C2048):
            # Allocation can fail. The delayed send then passes null.
            var = 0x12180F0 if site == 0x4C1FB8 else 0x12180F8
            found = {(self.names[var], d, "?") for d in ("obj:0x00E31E2C", "none")}
        elif site == 0x6B2653:  # unlock arm after ret 4 at 0x6B2642
            found = {(self.names[0x112A5E8], "obj:0x00D5DBB0", "0")}
        elif site in (0x7218B2, 0x7218C1):  # direct or broadcast, same local
            fn = 0x721760
            found = {(self.names[0x112AD8C], "obj:0x00D5DBBC", "0")}
        elif site == 0x960C32:  # 0x960C10 is inside an instruction
            fn = 0x960B20
            found = {(self.names[0x11304D8], "none", "0")}
        elif site in (0x989E92, 0x989ED2):  # message at [ebp-0x10]
            var = 0x11302C0 if site == 0x989E92 else 0x11301C0
            found = {(self.names[var], "none", "0")}
        elif site == 0x7CC301:
            found = {(self.names[v], "none", "0") for v in self.exe.conversation_variables()}
            if len(found) != 5:
                sys.exit("unexpected conversation message variables")
        elif site == 0x6EC61A:
            # 0x6EBFF0, switch cases 0x52..0x59. The indexed load at
            # 0x6EC60B uses [esp + 4*ebp - 0x124], i.e. esp+0x24..40.
            fn = 0x6EBFF0
            found = {(self.names[v], "obj:0x00E31E2C", "0") for v in self.exe.tree_variables()}
        elif site in (0x4BA77B, 0x8F789B, 0x923E7A, 0x973BFA, 0x973C3C):
            # Aligned code after tables or an early return in the same function.
            fn, load, opcode, data = {
                0x4BA77B: (0x4BA760, 0x4BA763, "a1", "none"),
                0x8F789B: (0x8F7880, 0x8F7883, "a1", "reg"),
                0x923E7A: (0x923A70, 0x923E63, "a1", "none"),
                0x973BFA: (0x973BC0, 0x973BE1, "a1", "none"),
                0x973C3C: (0x973BC0, 0x973C22, "8b 15", "none"),
            }[site]
            found = {(self.names[self.exe.global_at(load, opcode)], data, "0")}
        elif site == 0x482B7F:
            # EBP-relative local; the caller supplies the force argument.
            found = {(self.names[self.exe.global_at(0x482B60, "8b 15")], "none", "?")}
        elif site in (0x72EADA, 0x86EAD2):
            # 0x72E93E branches to the common call; 0x86EA85 sets up a loop.
            fn, var = ((0x72E620, self.exe.global_at(0x72E93E, "8b 15")) if site == 0x72EADA
                       else (0x86E9C0, self.exe.global_at(0x86EA85, "a1")))
            found = {(self.names[var], "obj:0x00D5DBBC", "0")}
        elif site in (0x790697, 0x790ED9, 0x790F8F):
            branch = {0x790697: 0x791CA2, 0x790ED9: 0x791C76, 0x790F8F: 0x791C8C}[site]
            var = self.exe.forwarded_variable(branch, fn)
            found = {(self.names[var], "?", "0")}
        elif site in (0x81101F, 0x81109B, 0x8110B1, 0x8110FF):
            # Forward the original message. The two middle calls differ
            # only in the target listener (null or non-null).
            branch = {0x81101F: 0x810F5B, 0x81109B: 0x811058,
                      0x8110B1: 0x811058, 0x8110FF: 0x8110C2}[site]
            found = {(self.names[self.exe.global_at(branch, "3b 05")], "?", "0")}
        elif site in (0x8D00F7, 0x8EEA6C, 0x8EEA7F, 0x8F0264, 0x8F0436):
            # PostSpawn after Created. Null-target branches share the
            # message already constructed before the listener check.
            if site in (0x8EEA6C, 0x8EEA7F):
                fn = 0x8EE940
            load = {0x8D00F7: 0x8D00B2, 0x8EEA6C: 0x8EEA42, 0x8EEA7F: 0x8EEA42,
                    0x8F0264: 0x8F0221, 0x8F0436: 0x8F03EE}[site]
            var = self.exe.global_at(load, "8b 0d" if site == 0x8F0264 else "8b 15")
            found = {(self.names[var], "mem" if site == 0x8D00F7 else "none", "0")}
        elif site in (0x7EC478, 0x7EC48B, 0x7ED44D, 0x7ED45C, 0x7ED80F, 0x7ED81E):
            # Scheduled event (+0x0C message, +8 data, +0x14 target).
            # 0xD6FFAC is the vtable at +0, not a message hash. 0x4080D0
            # copies the variable at +0x0C directly or via 0x7EC360.
            if site in (0x7ED80F, 0x7ED81E):
                fn = 0x7ED640
            found = {("[obj+0xC]", "mem", "0")}
        elif site in (0x44088C, 0x47A250, 0x6BE7D8, 0x70D0EB, 0x901D58, 0x9020AC):
            # Relative to the queue node, current list entry or handler's
            # incoming this, not necessarily the start of a Base object.
            offset, data = {
                0x44088C: (0xC, "mem"), 0x47A250: (0, "mem"),
                0x6BE7D8: (0x2C, "mem"), 0x70D0EB: (0x390, "none"),
                0x901D58: (0x24, "mem"), 0x9020AC: (0x1C, "reg"),
            }[site]
            if site == 0x70D0EB:
                fn = 0x70CE60
            found = {("[obj+0x%X]" % offset, data, "0")}
        elif site in (0x8A6D0B, 0x8B3377, 0x901588):
            # 0x45CA00 constructs the data before ADD adjusts this.
            offset = {0x8A6D0B: 0x60, 0x8B3377: 0x6C, 0x901588: 0x18}[site]
            found = {("[obj+0x%X]" % offset, "obj:0x00E31E2C", "0")}
        elif site in (0x45E874, 0x8A60CB):
            # Name/hash from the caller, data constructed by 0x45CA00.
            found = {("?", "obj:0x00E31E2C", "0")}
        elif site == 0x854AF7:
            # 0x854820 is in the middle of this routine. The branch at
            # 0x85477A either exits or constructs DamageInfo at esp+0x18.
            # EBX stays zero. Its push moves the same packet to esp+0x1C.
            fn = 0x854750
            self.exe.expect(fn, "81 ec a4 00 00 00 53 55 56")
            self.exe.expect(0x85477A, "0f 84 a3 03 00 00 8d 4c 24 18 e8 97 95 ff ff 8b 47 04 33 db")
            self.exe.expect(0x854AE8, "53 8d 4c 24 1c 51 83 c5 3c 55 68 94 dd 12 01 e8 b4 40 bb ff")
            var = 0x112DD94
            table = self.exe.constructed(0x84DD20)
            if (self.names.get(var) != "iMsgDamage" or table != ("imm", 0xD6A7A8)
                    or "ebx" not in self.exe.zero_registers(fn, site)):
                sys.exit("unexpected bullet damage call at %#x" % site)
            found = {(self.names[var], "obj:0x%08X" % table[1], "0")}
        elif site == 0x845DDF:
            # 0x408240 interns the caller's string; the local data is zero.
            found = {("?", "none", "0")}
        if site == 0x402F73:
            # EDI+0x34, the stream event used by 0x402F40 below.
            found = {("[obj+0x0]", "obj:0x00E2F0CC", "1")}
        if target == 0x402050:
            found = self.variable_send(site, found)
        if any(f[0] != "?" for f in found):
            found = {f for f in found if f[0] != "?"}
        for msg, data, force in sorted(found) or [("?", "?" if kind != "listen" else "", "?" if kind != "listen" else "")]:
            self.rows.append((kind, site, fn, target, msg, data, force))

    def other_broadcasts(self):
        # The stream constructor initializes the event at +0x34.
        # 0x402F40 reads the message variable in ECX, not on the stack.
        exe = self.exe
        exe.expect(0x4024C6, "c7 46 34 cc f0 e2 00 89 7e 38 89 7e 3c 89 7e 40 89 7e 44")
        exe.expect(0x402F5B, "8b 11 8d 0c 24 8d 47 34 6a 01 51 89 54 24 08 "
                   "89 44 24 0c c6 44 24 10 00 e8 88 5a 00 00")
        for site in exe.calls(0x402F40):
            fn, states = self.states(site)
            found = {(self.variable_of(r.get("ecx")), "obj:0x00E2F0CC", "1") for r, _, _ in states}
            self.add("send", site, fn, 0x402F40, found)
        # 0x7FFF40 builds the reference on the stack. The first
        # argument points to the message variable. ECX is the object.
        exe.expect(0x7FFF40, "83 ec 18 85 c9 c7 04 24 2c 1e e3 00 74 05 8d 41 48")
        exe.expect(0x7FFF73, "8b 44 24 1c 8b 08 8d 44 24 0c 8d 14 24 6a 00 50 "
                   "89 4c 24 14 89 54 24 18 c6 44 24 1c 00 e8 6b 8a c0 ff")
        exe.expect(0x7A3CD0, "8b 83 10 21 00 00 c1 e8 0e a8 01 8b ce 74 07 "
                   "68 84 b3 12 01 eb 05 68 04 b9 12 01")
        for site in exe.calls(0x7FFF40):
            fn, states = self.states(site)
            variables = {self.variable_of(st.get(sp)) for _, st, sp in states}
            if site == 0x79F3CC:
                # The switch of 0x79F100 selects the field in ESI.
                # It is not necessarily the object at offset zero.
                exe.expect(0x79F3C9, "56 8b cf")
                fn = 0x79F100
                variables = {"[obj]"}
            self.add("send", site, fn, 0x7FFF40, {(v, "obj:0x00E31E2C", "0") for v in variables})
        # The UI reply selects argument three ('1') or four (otherwise).
        # Keep both branches. The zero in EBX goes into data and force.
        exe.expect(0x929A2C, "33 db")
        exe.expect(0x929A41, "8b 54 24 2c 83 c4 10 80 3d 90 00 13 01 31 53 8d 4c 24 08 "
                   "89 5c 24 0c 88 5c 24 10 51 74 04 8b 54 24 28 8b 02 89 44 24 0c "
                   "e8 92 ef ad ff")
        for site in exe.calls(0x929A20):
            fn, states = self.states(site)
            found = {(self.variable_of(st.get(sp + off)), "none", "0")
                     for _, st, sp in states for off in (8, 12)}
            self.add("send", site, fn, 0x929A20, found)

    def variable_send(self, site, found):
        # ADD of a field offset to a pointer, with push 0 and push reg.
        # Offsets are relative to the register at the ADD, not necessarily
        # to a SimGroup object. Never infer a name from an offset.
        fields = {
            0x6AA6AF: (0x5C, "83 c0 5c 6a 00 50"),
            0x6AA6CC: (0x54, "6a 00 83 c3 54 53"),
            0x70C9DF: (0x1C8, "05 c8 01 00 00 6a 00 50"),
            0x70CB0E: (0x1D8, "05 d8 01 00 00 6a 00 50"),
            0x70D3BD: (0x1D8, "05 d8 01 00 00 6a 00 50"),
            0x7AD7B0: (0xE8, "6a 00 81 c6 e8 00 00 00 56"),
            0x7BFC9F: (0x64, "6a 00 83 c6 64 56"),
        }
        if site in fields:
            offset, pattern = fields[site]
            self.exe.expect(site - len(bytes.fromhex(pattern)), pattern)
            return {("[obj+0x%X]" % offset, "none", "0")}
        if site == 0x88ED24:
            # EDI = listener + 0x14. JNE to 0x88EC68 then JNE to
            # 0x88ECC7 skips the other arm which overwrites EDI.
            self.exe.expect(0x88EA63, "8d 7e 14 0f 85 fc 01 00 00")
            self.exe.expect(0x88EC68, "3b 05 5c 68 20 01 75 57")
            self.exe.expect(0x88ED21, "6a 00 57")
            return {("[obj+0x14]", "none", "0")}
        if site in (0x8E52DA, 0x8E5303):
            # DynamicJob listener. The old stage index is checked against
            # 0..2. After 0x8E2CA0 the second send reads the index again.
            self.exe.expect(0x8E529F, "8b 86 a0 01 00 00 85 c0 7c 75 83 f8 03 7d 70 c1 e0 05 03 c6")
            self.exe.expect(0x8E52CD, "05 b4 01 00 00 83 38 00 74 0b 6a 00 50")
            self.exe.expect(0x8E52F0, "8b 96 a0 01 00 00 c1 e2 05 8d 84 32 a4 01 00 00 6a 00 50")
            base = 0x1B4 if site == 0x8E52DA else 0x1A4
            return {("[obj+0x%X+0x20*i]" % base, "none", "0")}
        # force=0 from outside the short backward window. Each entry
        # records the source of zero and the push (not the message).
        zero = {
            # ECX stays zero along both branches to the common call.
            0x895682: (0x89562D, "33 c9", 0x895671, "51 8d 56 1c 52 eb 0a"),
            0x8BAA20: (0x8BA694, "33 ff", 0x8BAA1A, "57"),
            # The switch at 0x924968 bypasses the arm changing EDI.
            0x924A95: (0x92495B, "33 ff", 0x924A8F, "57"),
            # ECX via 0x92D0FA, 0x92D132, 0x92D15D (past two returns).
            0x92D179: (0x92D0C1, "33 c9", 0x92D173, "51"),
            # EAX is pushed only if the test immediately before it is zero.
            0x93A2C9: (0x93A2BF, "85 c0 75 13", 0x93A2C3, "50"),
            0x957C04: (0x957B77, "33 db", 0x957BFE, "53"),
            0x9654CF: (0x9653FD, "33 db", 0x9654C9, "53"),
            0x968589: (0x96810F, "33 ed", 0x968583, "55"),
            0x968601: (0x96810F, "33 ed", 0x9685FB, "55"),
            0x973098: (0x972B6A, "33 ff", 0x973090, "57"),
            0x981868: (0x98169E, "33 db", 0x981862, "53"),
            0x981D5D: (0x981B87, "33 db", 0x981D57, "53"),
        }
        # The conditional jump takes the pushed zero past a return
        # or a different arm to the push of the message variable.
        branches = {
            0x9655A3: (0x965567, "6a 00 74 33"),
            0x96B982: (0x96B96A, "6a 00 74 0f"),
            0x96BAA2: (0x96BA8A, "6a 00 74 0f"),
            0x9830F4: (0x9830E2, "6a 00 74 09"),
        }
        if site in zero:
            src, opcode, push, instruction = zero[site]
            self.exe.expect(src, opcode)
            self.exe.expect(push, instruction)
            if site == 0x895682:
                self.exe.expect(0x89567D, "51 8d 46 1c 50")
        elif site in branches:
            self.exe.expect(*branches[site])
            alternate = {
                0x96B982: (0x96B9D6, "6a 00 74 a3"),
                0x96BAA2: (0x96BAF6, "6a 00 74 a3"),
                0x9830F4: (0x9830A1, "6a 00 74 4a"),
            }
            if site in alternate:
                self.exe.expect(*alternate[site])
        else:
            return found
        return {(msg, data, "0") for msg, data, _ in found}

    def text(self):
        out = [
            "# Places of godfather2.exe (PC 1.0.789.0) that name a message, subscribe to it or",
            "# put it on the bus. Generated by research/bus_sites.py from the executable; do",
            "# not edit by hand. Columns (tab-separated): kind, site, function, call, message,",
            "# data, force. See docs/analysis/message-bus.md.",
        ]
        for kind, site, fn, target, msg, data, force in self.rows:
            out.append("%s\t0x%08X\t0x%08X\t0x%08X\t%s\t%s\t%s" % (kind, site, fn, target, msg, data, force))
        return "\n".join(out) + "\n"


def main():
    if len(sys.argv) < 2 or sys.argv[1] not in ("build", "check", "stats"):
        sys.exit(__doc__)
    game = os.environ.get("EARS_GF2_DIR")
    if not game:
        sys.exit("EARS_GF2_DIR is not set")
    sites = Sites(Exe(os.path.join(game, "godfather2.exe")))
    sites.collect()
    if sys.argv[1] == "build":
        sys.stdout.write(sites.text())
    elif sys.argv[1] == "check":
        if open(sys.argv[2]).read() != sites.text():
            sys.exit("%s is out of date" % sys.argv[2])
        # Every name the code gives to the bus is a message of the engine list.
        listed = os.path.join(os.path.dirname(os.path.abspath(sys.argv[2])), "engine_messages.txt")
        known = {l.strip().lower() for l in open(listed) if l.strip() and not l.startswith("#")}
        missing = sorted({r[4] for r in sites.rows if r[0] == "name" and r[4].lower() not in known})
        if missing:
            sys.exit("not in engine_messages.txt: %s" % ", ".join(missing))
        if len(set(sites.rows)) != len(sites.rows):
            sys.exit("duplicate bus site rows")
        print("ok: %d rows" % len(sites.rows))
    else:
        c = collections.Counter()
        named = collections.defaultdict(set)
        for kind, _, _, target, msg, data, _ in sites.rows:
            c[kind] += 1
            c["%s via 0x%X" % (kind, target)] += 1
            if kind in ("send", "direct", "delayed"):
                what = "named" if not msg.startswith(("[", "var:", "hash:", "?")) else msg.split("+")[0].split(":")[0]
                c["%s message %s" % (kind, what)] += 1
                c["%s data %s" % (kind, data.split(":")[0])] += 1
                if what == "named":
                    named[msg].add(data)
        for k in sorted(c):
            print("%6d  %s" % (c[k], k))
        print("%6d  variables with a name" % len(sites.names))
        print("%6d  named messages with a sender in engine code" % len(named))
        print("%6d  of them always without data" % sum(1 for v in named.values() if v == {"none"}))
        objects = [v for v in named.values() if all(x.startswith("obj:") for x in v)]
        print("%6d  of them with an object or stack local at every site" % len(objects))
        print("%6d  of those with every table resolved" % sum("obj:?" not in v for v in objects))


if __name__ == "__main__":
    main()
