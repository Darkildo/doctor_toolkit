#!/usr/bin/env python3
"""Put names the game does not know into a copy of a save, or look them up in one.

    python3 research/save_unknown.py make SAVE OUT CASE...
    python3 research/save_unknown.py find SAVE

SAVE is a file of PC 1.0.789.0 with at least one accepted job. The copy gets new
checksums. It shows what the game does with the traces of a removed mod.

Cases that replace a name (expected to crash the loader, see docs/formats/save.md):
    job      GUID of the first accepted DynamicJob
    person   GUID of the SimNpc in role 1 of that job
    giver    GUID of the first PersonOfInfluence

Cases that change something else:
    actor=N  bit pattern of the flags of role 1
    third=N  the job becomes steal_proto, the only one with a third role: venue 7 in role 1,
             venue N in role 2
    others   an unknown entry in every other chunk that is a list of names

`find` lists which of the added names are present, by chunk.
Never run it on a player's own file: OUT must not exist.
"""

import struct
import sys
from pathlib import Path

BLOCK1, BLOCK2, CAPACITY = 0x2850, 0x2964, 0x40000
# One GUID per chunk, so that `find` can tell where a name ended up.
NAMES = {
    "jobs/job": 0xC8ED3B85, "jobs/person": 0xC8ED3B85, "jobs/giver": 0xC8ED3B85,
    "player-family": 0x253131B5, "variables": 0xE60B027D, "streams": 0x964A0392,
    "buildings/building": 0x32B7D466, "buildings/guard": 0x32B7D466, "cities": 0x874F7077,
    "object-state": 0xE65530E4, "families/family": 0x0B604DD4, "families/own member": 0x0B604DD4,
    "families/rival member": 0x0B604DD4, "families/vendetta": 0x0B604DD4,
    "dialogue-people": 0x73A2895D, "broken-objects": 0x8D946A1B, "favors": 0x57600D39,
    "root": 0xC14C90E8, "player": 0x7B80C13A, "inventory": 0x5BEEA32A, "unknown chunk": 0x0DDBA11D,
}
STEAL_PROTO = bytes.fromhex("a1eec8582189e8d6574f4f3732393058")
INDEX = {name: i for i, name in enumerate(NAMES)}


def guid(name):
    return struct.pack("<4I", 0xD0C70500 + INDEX[name], 0x5A5A0151, 0x4D4F4442, 0x30313233)


def word(name):
    """A 32-bit name: hashes and building numbers."""
    return 0xD0C70500 + INDEX[name]


def table():
    out = []
    for i in range(256):
        v = i << 24
        for _ in range(8):
            v = ((v << 1) ^ (0x04C11DB7 if v & 0x80000000 else 0)) & 0xFFFFFFFF
        out.append(v)
    return out


TABLE = table()


def crc(data):
    v = int.from_bytes(data[:4], "big") ^ 0xFFFFFFFF
    for b in data[4:]:
        v = (((v << 8) | b) ^ TABLE[v >> 24]) & 0xFFFFFFFF
    return v ^ 0xFFFFFFFF


def u32(b, at):
    return struct.unpack_from("<I", b, at)[0]


def u16(b, at):
    return struct.unpack_from("<H", b, at)[0]


def bump(b, at, fmt="<I"):
    struct.pack_into(fmt, b, at, struct.unpack_from(fmt, b, at)[0] + 1)


def read(path):
    raw = Path(path).read_bytes()
    if len(raw) != 0x42964 or raw[:4] != b"RGMH":
        raise SystemExit(f"{path}: not a save of PC 1.0.789.0")
    stored = struct.unpack_from("<3I", raw, 0x2844)
    real = crc(raw[BLOCK1:BLOCK2]), crc(raw[BLOCK2:]), crc(raw[0x2834:0x284C])
    if stored != real:
        raise SystemExit(f"{path}: checksum mismatch")
    chunks, at, end = [], BLOCK2 + 4, BLOCK2 + u32(raw, BLOCK1 + 0xC)
    while at < end:
        n = u32(raw, at + 8)
        chunks.append((u32(raw, at), bytearray(raw[at + 12 : at + 12 + n])))
        at += 12 + ((n + 3) & ~3)
    return raw, chunks


def write(path, raw, chunks):
    body = bytearray(raw[BLOCK2 : BLOCK2 + 4])
    for key, data in chunks:
        body += struct.pack("<3I", key, 0, len(data)) + data + bytes(-len(data) % 4)
    if len(body) > CAPACITY:
        raise SystemExit("the block is full")
    out = bytearray(raw[:BLOCK2]) + body + bytes(CAPACITY - len(body))
    struct.pack_into("<I", out, BLOCK1 + 0xC, len(body))
    struct.pack_into("<2I", out, 0x2844, crc(out[BLOCK1:BLOCK2]), crc(out[BLOCK2:]))
    struct.pack_into("<I", out, 0x284C, crc(out[0x2834:0x284C]))
    with open(path, "xb") as f:
        f.write(out)


def families(d):
    """(offset, words, offset after each list) of every record; corleone ends with books."""
    at, out = 0x18, []
    for i in range(u16(d, 2)):
        w = struct.unpack_from("<24I", d, at)
        a = at + 0x60 + 4 * (w[9] + w[10])
        b = a + 8 * w[11]
        c = b + 0x50 * w[12]
        e = c + 4 * w[13] + 0x10 * (w[14] + w[15])
        if i == 0:
            e += 0x20
            for _ in range(4):
                e += 0x10 + 4 * u32(d, e)
        out.append((at, w, a, b, c, e))
        at = e
    if at != len(d):
        raise SystemExit("families: wrong layout")
    return out


def member(name):
    r = bytearray(0x50)
    r[:16] = guid(name)
    struct.pack_into("<I", r, 0x10, 1)
    struct.pack_into("<I", r, 0x30, 0xFFFFFFFF)
    struct.pack_into("<I", r, 0x34, 2)
    r[0x40:0x50] = bytes.fromhex("BADBADBABEEFBEEFEAC15A5591100911")
    return r


def others(by):
    d = by["player-family"]
    bump(d, 8)
    d += bytes(24) + guid("player-family") + b"\x01\0\0\0"
    d = by["variables"]
    bump(d, 0)
    d += struct.pack("<2I", word("variables"), 1)
    d = by["streams"]
    bump(d, 0)
    d += struct.pack("<I2H", word("streams"), 1, 0)

    # A guard of a known family in the first building, then an unknown building.
    d = by["buildings"]
    fam = by["families"]
    recs = families(fam)
    rival = recs[1][1][0]
    first = 0x14
    n = u32(d, first + 14 * 4)
    at = first + 0x60 + 0x14 * n
    d[at:at] = struct.pack("<I", rival) + guid("buildings/guard")
    bump(d, first + 14 * 4)
    bump(d, 2, "<H")
    r = bytearray(d[first : first + 0x60])
    struct.pack_into("<I", r, 0, word("buildings/building"))
    struct.pack_into("<2I", r, 14 * 4, 0, 0)
    d += r

    d = by["cities"]
    bump(d, 4)
    d += struct.pack("<2I", word("cities"), 1)
    d = by["object-state"]
    bump(d, 0)
    d += guid("object-state") + struct.pack("<IiIII", 0x137726B7, -1, 0, 1, 0)

    # From the last record to the first: offsets of the earlier ones stay valid.
    at, w, a, b, c, e = recs[1]
    fam += fam[at : at + 0x24] + bytes(0x3C)
    struct.pack_into("<I", fam, len(fam) - 0x60, word("families/family"))
    bump(fam, 2, "<H")
    fam[c:c] = member("families/rival member")
    fam[b:b] = struct.pack("<If", word("families/vendetta"), 1.0)
    bump(fam, at + 12 * 4)
    bump(fam, at + 11 * 4)
    at, w, a, b, c, e = recs[0]
    fam[c:c] = member("families/own member")
    bump(fam, at + 12 * 4)

    d = by["dialogue-people"]
    mask = u32(d, 0)
    if mask >> 27 & 1:
        raise SystemExit("dialogue-people: the last place is taken")
    struct.pack_into("<I", d, 0, mask | 1 << 27)
    d += guid("dialogue-people")
    d = by["broken-objects"]
    bump(d, 4)
    d += struct.pack("<I", u32(by["buildings"], first)) + guid("broken-objects")
    d = by["favors"]
    bump(d, 2, "<H")
    d += guid("favors") + struct.pack("<2I", 1, 0)
    d = by["root"]
    d += guid("root") + struct.pack("<I", 1000)
    d = by["player"]
    bump(d, 8)
    d += struct.pack("<I", word("player"))

    # Slot 0 of the inventory holds a weapon whose template and object are unknown.
    d = by["inventory"]
    if u32(d, 8):
        raise SystemExit("inventory: slot 0 is taken")
    d[8:12] = struct.pack("<I", 1) + guid("inventory") * 2 + struct.pack("<2I", 0, 10)


def make(src, dst, cases):
    raw, chunks = read(src)
    known = {key: name.split("/")[0] for name, key in NAMES.items()}
    by = {known[k]: d for k, d in chunks if k in known}
    jobs = by["jobs"]
    accepted = u16(jobs, 4)
    if not accepted:
        raise SystemExit(f"{src}: no accepted job")
    role1 = 0x10 + 0x4C
    for case in cases:
        if case == "job":
            jobs[0x10:0x20] = jobs[0x20:0x30] = guid("jobs/job")
        elif case == "person":
            jobs[role1 + 4 : role1 + 20] = guid("jobs/person")
        elif case == "giver":
            at = 0x10 + 0xC0 * accepted
            jobs[at : at + 16] = guid("jobs/giver")
        elif case.startswith("actor="):
            struct.pack_into("<I", jobs, role1, int(case[6:], 0))
        elif case.startswith("third="):
            jobs[0x10:0x20] = jobs[0x20:0x30] = STEAL_PROTO
            for at, venue in (role1, 7), (role1 + 0x28, int(case[6:])):
                jobs[at : at + 0x28] = bytes(0x14) + struct.pack("<I", venue) + bytes(0x10)
        elif case == "others":
            others(by)
            chunks.append((NAMES["unknown chunk"], bytearray(guid("unknown chunk"))))
        else:
            raise SystemExit(f"unknown case {case}")
    write(dst, raw, chunks)
    read(dst)


def find(path):
    _, chunks = read(path)
    for name, key in NAMES.items():
        for k, d in chunks:
            if k == key:
                n = d.count(struct.pack("<I", word(name)))
                print(f"{name:24} {'kept' if n else 'absent'}")
                break
        else:
            print(f"{name:24} no chunk")


if __name__ == "__main__":
    if len(sys.argv) >= 5 and sys.argv[1] == "make":
        make(sys.argv[2], sys.argv[3], sys.argv[4:])
    elif len(sys.argv) == 3 and sys.argv[1] == "find":
        find(sys.argv[2])
    else:
        raise SystemExit(__doc__)
