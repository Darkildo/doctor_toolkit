"""Verify yes/no SimGroup readers on PC 1.0.789.0.

EARS_GF2_DIR=... python3 research/field_bools.py SG_DUMP [readers.json]

The manual table is also used by attr_types.py, without needing capstone
or access to the game. Entries give the packet, index, function, switch
target, count of explicit values on objects, test and destination. Each
test compares with zero. Two of them use only the low byte.
"""
from collections import Counter, defaultdict
from pathlib import Path
import json
import sys
import tomllib

BRANCHES = {
    (0x057B9741, 1): (0x006C2930, 0x006C29CB, 2, "seta", "[esi + 0x98]"),
    (0x057B9741, 48): (0x006C2930, 0x006C2DF7, 2, "seta", "[0xe50fb4]"),
    (0x22E87490, 1): (0x009BB3F0, 0x009BB48F, 1, "bl"),
    ("AnimateLight", 20): (0x0070E8D0, 0x0070EDBA, 40, "setne", "[esi + 0x242]"),
    ("AnimateLight", 28): (0x0070E8D0, 0x0070EDD5, 207, "setne", "[esi + 0x241]"),
    ("Gun", 13): (0x00700270, 0x0070072F, 87, "mask", "dword ptr [esi + 0x2d8]", 0x100),
    (0x37F596AA, 2): (0x0086B610, 0x0086B6C4, 1, "mask", "word ptr [esi + 0xc8]", 8),
    (0x37F596AA, 8): (0x0086B610, 0x0086B71F, 1, "mask", "word ptr [esi + 0xc8]", 0x80),
    (0x3C0D84C8, 13): (0x0094D450, 0x0094D5EF, 8, "setne", "[esi + 0x9c]"),
    ("UIHudTutorial", 3): (0x0094F7A0, 0x0094F83F, 15, "mask", "byte ptr [esi + 0x68]", 1),
    ("SetAudioMix", 3): (0x0047EDF0, 0x0047EF77, 24, "setne", "[ebp + 0x78]"),
    ("SetAudioMix", 4): (0x0047EDF0, 0x0047EF90, 1, "setne", "[ebp + 0x79]"),
    ("Item", 5): (0x00706C80, 0x007070C5, 828, "mask", "dword ptr [esi + 0x1d0]", 0x800),
    ("Item", 9): (0x00706C80, 0x00706EC3, 576, "mask", "dword ptr [esi + 0x1d0]", 0x10),
    ("Item", 11): (0x00706C80, 0x00706DEB, 20, "mask", "dword ptr [esi + 0x1d0]", 8),
    ("Item", 12): (0x00706C80, 0x00706E12, 119, "mask", "dword ptr [esi + 0x1d0]", 4),
    ("Item", 13): (0x00706C80, 0x00706E39, 794, "mask", "dword ptr [esi + 0x1d0]", 2),
    ("InGameVideoPlayer", 5): (0x0084FCD0, 0x0084FDB9, 1, "mask", "dword ptr [esi + 0x90]", 2),
    ("InGameVideoPlayer", 6): (0x0084FCD0, 0x0084FDDA, 30, "mask", "dword ptr [esi + 0x90]", 4),
    ("InGameVideoPlayer", 7): (0x0084FCD0, 0x0084FDFB, 30, "mask", "dword ptr [esi + 0x90]", 8),
    (0x7C32D73B, 5): (0x0085C150, 0x0085C237, 1, "setne", "[0xe540c8]"),
    (0x82222D2E, 13): (0x008212C0, 0x0082175D, 104, "sete", "[esi + 0x121]"),
    (0x82610853, 3): (0x00895210, 0x008952BC, 7, "method"),
    (0xAEAF6570, 3): (0x008B26F0, 0x008B279D, 59, "method"),
    ("MicrophoneManager", 1): (0x0047D9A0, 0x0047DA88, 1, "setne", "[edx + 0x84]"),
    ("MicrophoneManager", 2): (0x0047D9A0, 0x0047DAA7, 1, "setne", "[edx + 0x8c]"),
    ("GangsterNpcRequester", 0): (0x006BA9B0, 0x006BAA01, 46, "mask", "dword ptr [esi + 0x84]", 1),
    ("GangsterNpcRequester", 1): (0x006BA9B0, 0x006BAA28, 49, "mask", "dword ptr [esi + 0x84]", 2),
    ("GangsterNpcRequester", 2): (0x006BA9B0, 0x006BAA4F, 48, "mask", "dword ptr [esi + 0x84]", 4),
    ("HealthWatcher", 3): (0x00901270, 0x00901329, 2, "subscribe"),
    ("PhoneMessage", 3): (0x006AB580, 0x006AB6F6, 10, "setne", "[esi + 0x99]"),
    (0xE801BFE5, 0): (0x0098EEE0, 0x0098EF33, 1, "subscribe"),
    ("ThrowableItem", 16): (0x0070A6C0, 0x0070A727, 51, "seta", "[esi + 0x39c]"),
    ("TODSequencerAction", 7): (0x00833760, 0x0083383B, 34, "setne", "[esi + 0xc4]"),
    ("FadeScreenFx", 1): (0x007038D0, 0x0070393F, 6, "mask", "dword ptr [esi + 0x60]", 0x80000000),
}

LOW_BYTE = {("SetAudioMix", 4), ("HealthWatcher", 3)}
# The decompilation heuristic of logic_readers.py suggests bool for these.
# Keep as controls: 3-way choices and Base's flags are not booleans.
REJECTED = {("NPC", 54), ("WhiteboxCar", 31), ("WhiteboxCar", 32), ("Base", 0)}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def instructions(exe, addr, limit):
    pos = exe.off(addr)
    return list(exe.md.disasm(exe.d[pos:pos + limit], addr))


def dispatch(exe, h, i, reader, target):
    """Match the packet, index decoder, unshifted jump table and case."""
    code = [f"{ins.mnemonic} {ins.op_str}" for ins in instructions(exe, reader, 1024)]
    push = code.index(f"push {h:#x}")
    start = code.index("call 0x43aff0", push)
    jump = next(p for p in range(start, len(code)) if code[p].startswith("jmp dword ptr [eax*4 + "))
    table = int(code[jump].split()[-1][:-1], 16)
    require(code[jump - 1].startswith("ja ") and code[jump - 2].startswith("cmp eax, "), "switch")
    bound = code[jump - 2].split()[-1]
    require(i <= (8 if bound == "edi" else int(bound, 0)), "index above limit")
    if code[jump - 3] != "call 0x43ab70":
        require(code[jump - 5] == "movzx eax, word ptr [eax + 4]" and
                code[jump - 3] == "mov eax, dword ptr [eax + 4]", "inline index")
    require(exe.u32(table + i * 4) == target, f"case {i} of {h:08x}")
    return code[start:jump]


def check_branch(exe, key, h):
    reader, target, _, test, *args = BRANCHES[key]
    prefix = dispatch(exe, h, key[1], reader, target)
    ins = instructions(exe, target, 96)
    ops = [f"{a.mnemonic} {a.op_str}" for a in ins]
    width = "byte" if key in LOW_BYTE else "dword"
    zero = {"Gun": "ebp", 0xE801BFE5: "edi"}.get(key[0], "0")
    if zero != "0":
        require(f"xor {zero}, {zero}" in prefix, "nonzero comparison")
    at = ops.index(f"cmp {width} ptr [eax + 8], {zero}")
    if key[0] in ("SetAudioMix", "MicrophoneManager"):
        require(at == 4 and ops[1].startswith("lea eax, [esp + ") and
                ops[2] == f"jne {ins[at].address:#x}" and ops[3].startswith("mov eax, "), "inline value")
    else:
        require(at == 2 and ops[1] == "call 0x43b210", "field iterator")
    block = ops[at + 1:]
    if test == "mask":
        dst, mask = args
        bits = {"dword": 32, "word": 16, "byte": 8}[dst.split()[0]]
        require(mask.bit_count() == 1, "not a single bit")
        require(block[0] == f"je {ins[at + 4].address:#x}", "wrong branch")
        operand = block[1].split()[-1]
        if operand == "edi":
            require(f"mov edi, {mask}" in prefix, "wrong bit register")
        else:
            require(int(operand, 0) == mask, "wrong bit")
        require(block[1] == f"or {dst}, {operand}" and block[2].startswith("jmp "), "OR")
        require(block[3] == f"and {dst}, {(1 << bits) - 1 - mask:#x}", "AND")
    elif test == "method":
        require(block[2] == f"je {ins[at + 6].address:#x}" and block[3].endswith("+ 0x1c]") and
                block[4] == f"jmp {ins[at + 7].address:#x}" and block[5].endswith("+ 0x20]") and
                block[6].startswith("call "), "method choice")
    elif test == "subscribe":
        end = block.index("call 0x408680")
        require(block[0][3:] == block[end + 1][4:] and block[0].startswith("je ") and
                block[end + 1].startswith("jmp ") and "push 0x120e93c" in block[:end], "subscription")
    elif test == "bl":
        require(block[0] == "setne bl" and instructions(exe, 0x009BB56B, 4)[0].mnemonic == "test" and
                instructions(exe, 0x009BB56B, 4)[0].op_str == "bl, bl",
                "temporary boolean")
    else:
        pos = 1 if key[0] == "MicrophoneManager" else 0
        require(block[pos].startswith(test + " "), "expected " + test)
        reg = block[pos].split()[1]
        store = pos + (2 if key[0] == 0x3C0D84C8 else 1)
        require(block[store] == f"mov byte ptr {args[0]}, {reg}", "condition byte")
    return width


def check_rejected(exe):
    """Four controls where the same heuristic loses cases or flags."""
    for mapping, table, i, expected in (
        (0x0072C7BC, 0x0072C758, 54 - 1, 0x0072C6C9),
        (0x0087A828, 0x0087A750, 31, 0x00879E84),
        (0x0087A828, 0x0087A750, 32, 0x00879EDC),
    ):
        slot = exe.d[exe.off(mapping + i)]
        require(exe.u32(table + 4 * slot) == expected, "control jump table")
    for addr, expected in (
        (0x0072C418, "add eax, -1"),
        (0x0072C6E4, "or dword ptr [esi + 0x1f5c], 0x400"),
        (0x0072C6F0, "or dword ptr [esi + 0x1f5c], 0x200"),
        (0x00879EC2, "cmp eax, 2"),
        (0x00879F1A, "cmp eax, 2"),
        (0x00446D9F, "test al, 1"),
        (0x00446DA7, "test dword ptr [ecx + 0x24], eax"),
        (0x00446DBC, "test al, 4"),
    ):
        ins = instructions(exe, addr, 16)[0]
        require(f"{ins.mnemonic} {ins.op_str}" == expected, f"control {addr:#x}")


def candidates(kinds, types, fields, data):
    """Subtract names and types, leaving the fields checked here in scope."""
    from class_behavior import phash

    logic = tomllib.loads((data / "logic_schema.toml").read_text())["packet"]
    tuned = tomllib.loads((data / "tunables.toml").read_text())["tunable"]
    named = {(int(p["hash"], 16), a["i"]) for p in logic.values()
             for a in p["attrs"] if a.get("name")}
    named.update((phash(t["class"]), t["attribute"]) for t in tuned if t["source"] == "simgroup")
    unknown = kinds.keys() - named - types.keys()
    pool = unknown | fields.keys()
    ints = {k for k in pool if kinds[k] == "int"}
    print(f"{len(pool)} fields including controls under review, {len(ints)} integers, "
          f"{len(unknown)} remaining")
    return ints


def check_data(root, readers_path=None):
    from attr_types import load_corpus
    from class_behavior import DATA, data_kinds, phash
    from exe_dis import Exe

    def index(key):
        n, i = key
        return (n if isinstance(n, int) else phash(n)), i

    fields = {index(k): k for k in BRANCHES}
    rejected = {index(k) for k in REJECTED}
    kinds = data_kinds()
    schema = tomllib.loads((Path(DATA) / "attr_types.toml").read_text())["packet"]
    types = {(int(p["hash"], 16), a["i"]): a for p in schema.values() for a in p["attrs"]}
    readers = json.loads(Path(readers_path).read_text()) if readers_path else {}
    pool = candidates(kinds, types, fields, Path(DATA))
    values = defaultdict(Counter)
    for _, packets in load_corpus(root, kinds):
        for h, attrs in packets:
            for i, v in attrs.items():
                if (h, i) in pool or (h, i) in rejected:
                    values[h, i][v] += 1
    print(f"{sum(set(values[k]) == {1} for k in pool)} fields with only explicit ones")
    if readers:
        tally = Counter(readers.get(f"{h:08x}:{i}", {}).get("type", "missing") for h, i in pool)
        print(f"integer candidates by heuristic: {dict(sorted(tally.items()))}")
    exe = Exe()
    check_rejected(exe)
    automatic = Counter()
    for (h, i), key in fields.items():
        reader, entry, count, test, *_ = BRANCHES[key]
        require(kinds[h, i] == "int" and values[h, i] == {1: count}, f"stock values for {key}")
        row = types[h, i]
        require(row["type"] == "bool" and row["conf"] == "exe" and
                row["seen"] == f"{count}/{count}" and f"0x{entry:08X}" in row["source"], f"schema {key}")
        if readers:
            info = readers[f"{h:08x}:{i}"]
            require(int(info["reader"], 16) == reader, f"reader {key}")
            automatic[info["type"]] += 1
        width = check_branch(exe, key, h)
        print(f"{h:08x}.{i} {reader:08X} -> {entry:08X} {count} {width} {test}")
    for h, i in sorted(rejected):
        require(types.get((h, i), {}).get("type") != "bool", "negative control")
        if readers:
            require(readers[f"{h:08x}:{i}"]["type"] == "bool", "recheck negative controls")
        print(f"excluded {h:08x}.{i} {dict(values[h, i])}")
    print(f"{len(fields)} bool, {sum(v[2] for v in BRANCHES.values())} values, "
          f"{len(rejected)} negative controls, heuristic {dict(automatic)}")


if __name__ == "__main__":
    check_data(*sys.argv[1:])
