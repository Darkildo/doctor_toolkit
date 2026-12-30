#!/usr/bin/env python3
"""Recompute the code and data facts of docs/analysis/game-bench.md §149.

EARS_GF2_DIR=<game dir> python3 research/family_topics.py DUMP TRB

DUMP is made by `doctor-toolkit dump --type simgroup`, TRB is the raw file of
entry 2600 of gf2/globals_global. PC 1.0.789.0. Requires capstone.

Checks the topics of passers-by that Family.2 and the crime rings name, the
reader of Bank.6, that the skill menu never lists the ring bonuses, that no
stock ring gives Reduced Law Costs, and how many characters share the
CombatBehavior of the made men.
"""
from collections import Counter
from hashlib import sha256
from pathlib import Path
from struct import unpack_from
import sys

from class_usage import groups, objects, packet, rel, sdbm
from exe_dis import Exe, SHA256

TOPICS, TOPIC_COUNT = 0xD6FC18, 69
PREFIX = 0x6A194E56  # SDBM of the unknown beginning of the names of family topics
MADE_MEN = bytes.fromhex("52b4c758ec79cb8541545a3032373358")
CODE = {
    # Family.2 -> topic: count it (a made man is gone) and clear it (the family is gone)
    0x7E8FFB: "mov ecx, dword ptr [eax + 0x70]", 0x7E8FFE: "mov eax, dword ptr [eax + 0x6c]",
    0x7E9011: "call 0x4db3a0", 0x7E901C: "call 0x7e8e10",
    0x7E8D9E: "mov eax, dword ptr [eax + 0x6c]", 0x7E8DB2: "call 0x4db3a0",
    0x7E8DE7: "mov dword ptr [ebx + edx*8 + 0x354], 0",
    0x7E8DF2: "mov dword ptr [ebx + edx*8 + 0x358], 0",
    0x8C87DB: "call 0x7e8ff0", 0x8C4081: "call 0x7e8d90",
    # Bank.6 on the page of the book
    0x914BA1: "mov eax, dword ptr [edi + 0xc]", 0x914BB9: "call 0x8934e0",
    0x914BC4: "comiss xmm0, dword ptr [0xd577a0]", 0x914BE0: "push 0xd84c70",
    # The menu takes list 0 or 1; category 2 goes into both, others into their own
    0x92AA03: "sete al", 0x92AA08: "call 0x9b9490", 0x92ABEF: "sete al", 0x92ABF4: "call 0x9b9490",
    0x92C714: "sete al", 0x92C718: "call 0x9b9490",
    0x9BAC31: "mov eax, dword ptr [esi + 0x74]", 0x9BAC34: "cmp eax, 2",
    0x9BAC44: "call 0x9b9e70", 0x9BAC4E: "call 0x9b9e70",
}


def more(text, value):
    for byte in text.lower().encode("ascii"):
        value = (byte + value * 0x1003F) & 0xFFFFFFFF
    return value


def main(dump, trb):
    exe = Exe()
    assert sha256(exe.d).hexdigest() == SHA256
    for va, want in CODE.items():
        i = next(exe.md.disasm(exe.d[exe.off(va):exe.off(va) + 16], va))
        assert f"{i.mnemonic} {i.op_str}" == want, hex(va)
    assert [exe.cstr(a) for a in (0xD84C70, 0xD59464, 0xD5DF4C)] == ["BankChecked", "Bank", "Unknown"]
    print("code", len(CODE), "instructions")

    topics = [exe.u32(TOPICS + 4 * i) for i in range(TOPIC_COUNT)]
    families, upgrades, shared = {}, {}, Counter()
    for path, d, offsets, _ in groups(dump):
        def text(pos):
            start = rel(d, pos)
            return d[start:d.index(b"\0", start)].decode("latin1")
        for _, packets in objects(d, offsets):
            for pos in packets:
                h, a = packet(d, pos)
                if h == sdbm("Family"):
                    families[text(a[1])] = text(a[2]) if 2 in a else ""
                elif h == sdbm("UpgradeData"):
                    upgrades[text(a[0])] = unpack_from("<I", d, a[3])[0] if 3 in a else 0
                elif h == sdbm("NPC") and 13 in a:
                    at = rel(d, a[13])
                    shared[MADE_MEN in (d[a[13]:a[13] + 16], d[at:at + 16] if at >= 0 else b"")] += 1
    for name, suffix in sorted(families.items()):
        h = more(suffix, PREFIX)
        if suffix:
            print("family", name, repr(suffix), f"{h:08X}", "topic", topics.index(h))
    assert more("corleone", PREFIX) not in topics and PREFIX not in topics

    data = Path(trb).read_bytes()
    count, at = unpack_from("<4I", data, 0x10)[3], unpack_from("<5I", data, 0x20)[3]
    names = {sdbm(n): n for n in upgrades}
    given = set()
    for row in range(at, at + count * 0x54, 0x54):
        ring, topic, bonus = (unpack_from("<I", data, row + o)[0] for o in (0, 0x48, 0x4C))
        given.add(names.get(bonus))
        print("ring", ring, "topic", topics.index(topic), "bonus", names.get(bonus))
    unreachable = [n for n, kind in upgrades.items() if kind == 4 and n not in given]
    print("ring bonuses no ring gives:", unreachable)
    assert unreachable == ["Reduced Law Costs", "Upgraded Associates"]
    print("characters with the CombatBehavior of the made men:", shared[True], "of", sum(shared.values()))


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(sys.argv[1], sys.argv[2])
