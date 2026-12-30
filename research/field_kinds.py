"""Reconcile twelve SimGroup kind disagreements on unmodified PC 1.0.789.0.

Run with EARS_GF2_DIR set: python3 research/field_kinds.py <simgroup_dump_dir>
The file kind is inferred from individual packets. Count their references
separately, since a packet can be shared between objects.
"""
from collections import Counter, defaultdict
from pathlib import Path
import struct
import sys

from class_behavior import DATA, FITS, attrs, data_kinds, load, phash
from class_usage import groups, objects, packet
from exe_dis import Exe
from simgroup_schema import plausible_float, small_int

# Packet, indices, inferred kind, reader kind. Keep the two corrected
# definitions here as controls even after 'class_behavior.py kinds' agrees.
CASES = (
    ("InterestingObject", (11,), "hash", "flags"),
    ("SendStimulus", (3,), "hash", "flags"),
    ("NPC", (9,), "hash", "flags"),
    ("UIHudMiniMapMarker", (6,), "hash", "int"),
    ("ZoneWorld", (1,), "hash", "int"),
    ("db90da76", (22, 38, 52), "float", "hash"),
    ("DynamicJobChatterFiles", (14, 17), "float", "hash"),
    ("CombatBehavior", (44, 45), "int", "int"),
)


def check_code(exe):
    """Check selected stores and uses, including both threshold branches."""
    checks = {
        0x007262E5: "mov dword ptr [esi + 0x110], edx",
        0x0071D798: "mov eax, dword ptr [esi + 0x110]",
        0x0071D7A5: "test cl, 1",
        0x007215C6: "or dword ptr [esi + 0x50], edx",
        0x00721924: "shr edx, 0x1f",
        0x0072C672: "mov dword ptr [esi + 0x1f54], eax",
        0x007B4F39: "test byte ptr [eax + 0x1f54], 1",
        0x00948565: "lea eax, [esi + 0x14c]",
        0x00948577: "call 0x43ad80",
        0x009477F6: "movzx ecx, byte ptr [esi + 0x14e]",
        0x009477FD: "movzx edx, byte ptr [esi + 0x14d]",
        0x00947804: "movzx eax, byte ptr [esi + 0x14c]",
        0x00478836: "mov dword ptr [ebp + 0x60], eax",
        0x00709F86: "mov dword ptr [edi], edx",
        0x00709FD5: "cmp edi, dword ptr [edx]",
        0x00709FDC: "add edx, 0x14",
        0x008E5626: "mov dword ptr [esi + 0x100], eax",
        0x008E56AD: "mov dword ptr [esi + 0x124], eax",
        0x008E5B40: "cmp dword ptr [eax], ecx",
        0x008E5B47: "add eax, 0x24",
        0x007229FA: "mov dword ptr [esi + 0x11c], 3",
        0x00722A04: "mov dword ptr [esi + 0x120], 2",
        0x0072322A: "sub edx, 1",
        0x0072322D: "mov dword ptr [esi + 0x11c], edx",
        0x00723244: "add dword ptr [esi + 0x11c], -1",
        0x0072324B: "mov dword ptr [esi + 0x120], eax",
        0x00733052: "mov esi, dword ptr [ecx + 0x2130]",
        0x00733058: "cmp esi, 9",
        0x0073305B: "ja 0x73307a",
        0x0073305D: "cmp esi, 7",
        0x00733060: "jge 0x73306a",
        0x00733062: "mov edx, dword ptr [edx + 0x11c]",
        0x0073306A: "mov edx, dword ptr [edx + 0x120]",
        0x00733070: "cmp dword ptr [ecx + 0x212c], edx",
        0x00733076: "jbe 0x73307a",
        0x0072339C: "call 0x43b1a0",
        0x0043B1A8: "add dword ptr [esi + 0xc], 1",
        0x0043B10B: "mov dword ptr [eax + 0x1c], ecx",
    }
    for va, expected in checks.items():
        off = exe.off(va)
        ins = next(exe.md.disasm(exe.d[off:off + 16], va, count=1))
        actual = f"{ins.mnemonic} {ins.op_str}"
        if actual != expected:
            raise ValueError(f"{va:08X}: {actual}, expected {expected}")
    for index, target in [(44, 0x0072321E), (45, 0x00723238)]:
        if exe.u32(0x007233C8 + index * 4) != target:
            raise ValueError(f"CombatBehavior.{index}: different reader")
    print(f"{len(checks)} instructions and two reader targets checked")


def check_data(root):
    selected = {(phash(n), i): (n, kind, read)
                for n, indices, kind, read in CASES for i in indices}
    kinds = data_kinds()
    schema = {}
    for line in (Path(DATA) / "simgroup_schema.txt").read_text().splitlines():
        if line and not line.startswith("#"):
            h, i, _, count, *_ = line.split()
            schema[int(h, 16), int(i)] = int(count)
    code = {(phash(a["packet"]), a["i"]): a["kind"] for _, a in attrs(load())}
    packets, refs = Counter(), defaultdict(Counter)
    pairs = Counter()
    hashes = {k[0] for k in selected}
    for _, d, offsets, _ in groups(root):
        counts = Counter(p for _, ps in objects(d, offsets) for p in ps)
        for pos, times in counts.items():
            if struct.unpack_from("<I", d, pos)[0] not in hashes:
                continue
            h, slots = packet(d, pos)
            for i, q in slots.items():
                k = h, i
                if k in selected:
                    packets[k] += 1
                    refs[k][struct.unpack_from("<I", d, q)[0]] += times
            if h == phash("CombatBehavior"):
                pair = tuple(struct.unpack_from("<I", d, slots[i])[0] for i in (44, 45))
                pairs[pair] += times
    print("packet.index file/code physical objects distinct most_common")
    for k, (name, kind, read) in selected.items():
        values = refs[k]
        guess = ("int" if all(map(small_int, values)) else
                 "float" if all(v == 0 or plausible_float(v) for v in values) else "hash")
        if not values or packets[k] != schema[k] or guess != kind or kinds[k] != kind or code[k] != read:
            raise ValueError(f"check corpus and both schemas for {name}.{k[1]}")
        examples = " ".join(f"{word:08X}x{n}" for word, n in values.most_common(3))
        print(f"{name}.{k[1]} {kind}/{read} {packets[k]} {values.total()} {len(values)} {examples}")
    if pairs != Counter({(5, 4): 5, (8, 5): 3}):
        raise ValueError(f"unexpected CombatBehavior values {pairs}")
    differences = {k for k in code if k in kinds and kinds[k] not in FITS[code[k]]}
    expected = {k for k, (_, kind, read) in selected.items() if kind not in FITS[read]}
    if differences != expected:
        raise ValueError(f"review other kind differences {differences ^ expected}")
    print(f"reviewed {len(selected)}, remaining discrepancies {len(differences)}")


if __name__ == "__main__":
    check_code(Exe())
    check_data(sys.argv[1])
