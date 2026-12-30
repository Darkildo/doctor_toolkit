#!/usr/bin/env python3
"""Check embedded GF2 PC speech animation banks and sample mouth channels.

doctor-toolkit extract "$EARS_GF2_DIR/gf2/globals_global.str" --type rcb -o RIG
python3 research/snu_clips.py "$EARS_GF2_DIR" RIG/*_rcb_b2b17079.bin

Read only. No audio decoding. See docs/formats/dialogues.md §5,
rig.md §2 and characters.md §6. The channel reader follows anim.rs,
limited to the three compressed schemes seen here.
"""
import hashlib
import math
import struct
import sys
from collections import Counter
from pathlib import Path

from snu_flags import entries
from speech_survey import sdbm


def word(buf, offset):
    return struct.unpack_from("<I", buf, offset)[0]


def face_bones(rig):
    names = Path(__file__).resolve().parents[1] / "data/gf2/bone_names.txt"
    known = {sdbm(n): n.decode() for n in names.read_bytes().splitlines()
             if n and not n.startswith(b"#")}
    skel, = (i for i in range(word(rig, 28), word(rig, 28) + 24 * word(rig, 24), 24)
             if word(rig, i) == sdbm(b"puppet"))
    count = word(rig, skel + 8)
    index = word(rig, skel + 20)
    hashes = {word(rig, i + 16): word(rig, i) for i in range(index, index + 20 * count, 20)}
    start = word(rig, 36)
    rec, = (word(rig, i + 4) for i in range(start, start + 8 * word(rig, 32), 8)
            if word(rig, i) == 0x3201A227)
    at, n = struct.unpack_from("<II", rig, rec)
    mask = rig[at:at + 4 * ((n + 31) // 32)]
    assert count == n == 102 and sdbm(mask) == 0x3201A227
    bones = [known[hashes[i]] for i in range(n) if mask[i // 8] & (1 << (i % 8))]
    assert len(bones) == 30
    print("mask", mask.hex(), *bones)
    return bones


def speech(folder):
    for path in sorted(folder.glob("GODFATH*.viv")):
        with path.open("rb") as f:
            for offset, size, name in list(entries(f)):
                assert name.endswith(".snu")
                f.seek(offset)
                h = f.read(48)
                if word(h, 8) <= 32 or word(h, 32) != 0xCAE87732:
                    yield name, {}
                    continue
                stop = word(h, 8)
                assert 48 <= stop <= size
                meta = h[32:] + f.read(stop - 48)
                assert struct.unpack_from("<II", meta, 4) == (1, 0xD1A3DDF5)
                chunks = {}
                for i in range(word(meta, 12)):
                    tag, pos, length = struct.unpack_from("<III", meta, 16 + 12 * i)
                    assert tag not in chunks and pos + length <= len(meta)
                    chunks[tag] = meta[pos:pos + length]
                yield name, chunks


def channel(data, at, scheme, parts, depth=0):
    header = struct.unpack_from("<H", data, at)[0]
    code, n = header & 15, header >> 4
    if code != 5:
        parts.append((at + 2, code, n))
        if code < 4:
            return at + 2 + 3 * (code + 1)
        return at + {4: 2 + 4*n, 6: 8 + n, 7: 8 + 2*n,
                     12: 2, 13: 2, 14: 2 + (n + 7)//8}[code]
    assert n and depth <= 2
    pos = at + (2 if scheme == 1 else 4)
    for _ in range(n):
        pos = channel(data, pos, scheme, parts, depth + 1)
    if scheme != 1:
        assert pos == at + struct.unpack_from("<H", data, at + 2)[0]
    return pos


def sample(data, parts, frame):
    for at, code, n in parts:
        if frame <= max(n - 1, 0):
            break
        frame -= max(n - 1, 0)
    else:
        raise ValueError("short channel")

    def f24(offset):
        return struct.unpack("<f", b"\0" + data[offset:offset+3])[0]

    if code < 4:
        v = f24(at)
        for i in range(code):
            v = v * frame + f24(at + 3 + 3*i)
        return v
    if code == 4:
        return struct.unpack_from("<f", data, at + frame * 4)[0]
    if code in (6, 7):
        q = data[at + 6 + frame] if code == 6 else struct.unpack_from("<H", data, at + 6 + frame*2)[0]
        return f24(at) + q * f24(at + 3)
    if code in (12, 13):
        return code - 12
    assert code == 14
    return (data[at + frame // 8] >> (frame % 8)) & 1


def scan(bank, bones):
    assert struct.unpack_from("<III", bank, 4) == (9, 0x3AF95C25, sdbm(b"puppet"))
    assert word(bank, 44) == 1
    clip = word(bank, word(bank, 48))
    kind = bank[clip + 4]
    assert kind in (0, 10) and word(bank, clip + 20) == 0x3201A227
    frames = word(bank, clip + (8 if kind else 24))
    mode = word(bank, clip + (40 if kind else 32))
    assert mode in (0x80000001, 0x80000003, 0x80000004)
    pos = clip + (64 if kind else 48)
    moving = set()
    for name in bones:
        for j in range(7):
            parts = []
            pos = channel(bank, pos, mode & 15, parts)
            duration = 1 + sum(max(0, n - 1) for _, _, n in parts)
            assert pos <= word(bank, 0) and duration in (1, frames)
            if j < 4 or duration == 1:
                continue
            values = [sample(bank, parts, i * (frames - 1) // 4) for i in range(5)]
            assert all(map(math.isfinite, values))
            if max(values) - min(values) > 1e-5:
                moving.add(name)
    return word(bank, clip), (kind, mode & 15), moving


def main(folder, rig):
    bones = face_bones(rig.read_bytes())
    totals, kinds, motion = Counter(), Counter(), Counter()
    clips = set()
    versions = [{}, {}]
    for name, chunks in speech(folder):
        spanish = name.startswith("audiostreams\\es\\")
        totals[spanish, tuple(map(hex, chunks))] += 1
        if 0x30B00ADF not in chunks:
            continue
        bank = chunks[0x30B00ADF]
        key, kind, moving = scan(bank, bones)
        stem = name.rsplit("\\", 1)[-1]
        assert stem not in versions[spanish]
        versions[spanish][stem] = (key, hashlib.sha256(bank).digest())
        clips.add(key)
        kinds[kind] += 1
        motion.update(sorted(moving))
        if any(b.startswith("orboris_") for b in moving):
            motion["any orboris"] += 1
        else:
            print("no lip displacement above threshold", name, hex(key))
    main, es = versions
    pairs = main.keys() & es.keys()
    print("shared filenames", len(pairs),
          "same clip hash", sum(main[s][0] == es[s][0] for s in pairs),
          "same bytes", sum(main[s][1] == es[s][1] for s in pairs))
    print("SNU", sum(totals.values()), totals)
    print("banks", sum(kinds.values()), "different clip hashes", len(clips), kinds)
    print("variable translations", motion)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
