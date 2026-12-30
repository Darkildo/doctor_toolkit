#!/usr/bin/env python3
"""Speech weights in GF2 PC files and a two-line event (dialogues.md §3.1).

doctor-toolkit dump "$EARS_GF2_DIR" --type chv -o CHV
python3 research/chv_choices.py CHV

Counts physical copies, then models the normal weighted draw for two
available lines. Does not estimate the distribution of game RNG state.
"""
import struct
import sys
from collections import Counter
from pathlib import Path

from exe_xrefs import Exe
from speech_survey import sdbm


def inspect(root):
    counts, weights, mixed = Counter(), Counter(), Counter()
    files = sorted(root.rglob("*_chv_*.bin"))
    if not files:
        raise ValueError("no chv files")
    for path in files:
        data = path.read_bytes()
        version, events, start = struct.unpack_from("<HHI", data)
        assert version == 3 and start == 8
        for at in range(start, start + events * 16, 16):
            key, count, name_at, rows = struct.unpack_from("<IIII", data, at)
            name = data[name_at:data.index(0, name_at)]
            assert key == sdbm(name)
            counts[count] += 1
            event_weights = []
            for i in range(count):
                weight, flag, index = struct.unpack_from("<fII", data, rows + 32*i + 20)
                assert flag == 1 and index == i
                event_weights.append(weight)
                weights[weight] += 1
            if len(set(event_weights)) > 1:
                mixed[name.decode()] += 1
                print(path.name, name.decode(), count, Counter(event_weights))
            if count == 2:
                assert event_weights == [1, 1]
    print("files", len(files), "events", sum(counts.values()), "two lines", counts[2])
    print("weights", weights, "mixed", mixed)


def f32(n):
    return struct.unpack("<f", struct.pack("<f", n))[0]


def draw():
    exe = Exe()
    scale = struct.unpack_from("<f", exe.d, exe.off(0x00E44590))[0]
    assert scale == f32(1 / 32767)
    for weight in (0.1, 10.0):
        for last in (-1, 0, 1):
            a = 0.0 if last == 0 else f32(weight)
            b = 0.0 if last == 1 else 1.0
            total = f32(a + b)
            picks = [int(f32(f32(f32(r * scale) * total) - a) >= 0)
                     for r in range(32768)]
            print("weight", weight, "last", last, "first row", picks.count(0),
                  "second row", picks.count(1), "choice at 32767", picks[-1])


if __name__ == "__main__":
    inspect(Path(sys.argv[1]))
    draw()
