#!/usr/bin/env python3
"""Check the PC 1.0.789.0 corpus and list the two controller maps.

    for t in cec shk ffn vfx sbk lua; do
        doctor-toolkit dump "$EARS_GF2_DIR" --type "$t" -o "$D/$t"
    done
    python3 research/ui_effects.py "$D" --lua [--actions]

See docs/formats/resource-types.md §§11,13,14 and docs/formats/vfx.md §4.
"""
import argparse
from collections import Counter
from pathlib import Path
from struct import iter_unpack, unpack_from


def resources(root, tag, count):
    paths = sorted(root.rglob(f"*_{tag}_*.bin"))
    assert len(paths) == count, (tag, len(paths), count)
    for path in paths:
        yield path.read_bytes()


def name(raw):
    return raw.split(b"\0", 1)[0].decode("ascii")


def sdbm(text):
    key = 0
    for byte in text.lower().encode("ascii"):
        key = (key * 65599 + byte) & 0xFFFFFFFF
    return key


def actions(root, show):
    decisions = {}
    for data in resources(root, "cec", 2):
        version, count, key, label = unpack_from("<HHIx33s", data)
        assert version == 1 and key == sdbm(name(label))
        assert unpack_from("<I", data, 0xBC)[0] == 0xC0
        assert len(data) == 0xC0 + count * 128
        keys = []
        steps = 0
        for i in range(count):
            at = 0xC0 + i * 128
            action, n, raw, category = unpack_from("<IB26s13s", data, at)
            assert action == sdbm(name(raw)) and 1 <= n <= 7
            keys.append(action)
            steps += n
            for j in range(n):
                axes, low, high, buttons, ignore = unpack_from("<4shhHH", data, at + 44 + 12 * j)
                assert buttons & ignore == 0 and high != 0
                if show:
                    print(i, name(category), name(raw), j, axes.hex(), low, high,
                          f"{buttons:04x}", f"{ignore:04x}")
                if name(raw).startswith("F2FDecision"):
                    decisions[name(raw)[11:]] = i, buttons, low, high
            assert not any(data[at + 44 + 12 * n:at + 128])
        assert keys == sorted(set(keys))
        print("cec", name(label), count, "actions,", steps, "steps")
    assert decisions == {"Down": (7, 2, 5, 200), "Left": (41, 4, 5, 200),
                         "Up": (43, 1, 5, 200), "Right": (81, 8, 5, 200)}, decisions


def vibration(root):
    patterns = Counter()
    channels = Counter()
    unsorted = 0
    for data in resources(root, "shk", 53):
        key, version, n, offset = unpack_from("<IHhI", data)
        assert key and version == 1 and offset == 12 and len(data) == 12 + n * 4
        events = tuple(iter_unpack("<HBB", data[offset:]))
        patterns[events] += 1
        channels.update(c for _, c, _ in events)
        unsorted += any(x[0] > y[0] for x, y in zip(events, events[1:]))
    assert channels == {1: 164, 2: 88} and unsorted == 13
    print("shk", len(patterns), "patterns,", unsorted, "not in time order,", dict(channels))


def fonts(root):
    metrics = Counter()
    for data in resources(root, "ffn", 6):
        n = unpack_from("<H", data, 10)[0]
        header = unpack_from("<3I", data, 0x14)
        metrics[name(data[32:64]), header] += 1
        count, start = unpack_from("<H2xI", data, 0x448)
        codes = set()
        indices = []
        pairs = {}
        edge_x = edge_y = 0
        reversed_x = []
        for i in range(n):
            right, w, h, _, x, y, u0, v0, u1, v1, size, offset = unpack_from(
                "<4H2h6H", data, 0x454 + i * 24)
            # Width is read unsigned at 0x0048B2BE. The atlas span is signed.
            if u1 < u0:
                reversed_x.append((right, w, u0, u1))
            else:
                assert w * 16 == u1 - u0
            assert h * 16 == v1 - v0
            edge_x = max(edge_x, 16 * x + u1 - u0)
            edge_y = max(edge_y, 16 * y + v1 - v0)
            codes.add(right)
            for j in range(offset, offset + size):
                indices.append(j)
                left, delta = unpack_from("<Hb", data, start + 3 * j)
                pairs.setdefault((left, right), delta)
        assert reversed_x == ([(0x3B, 0xFFFF, 7440, 7424)] if name(data[32:64]) == "buttons" else [])
        assert (edge_x, edge_y) == (16 * header[0], 16 * header[1])
        assert sorted(indices) == list(range(count))
        active = sum(l in codes and l != 0 and v != 0 for (l, _), v in pairs.items())
        print("ffn", name(data[32:64]), header, count, "entries,", active, "usable pairs")
    assert metrics == {
        ("impact_lt_std", (43, 50, 41)): 2,
        ("aachen_std_bold", (66, 64, 50)): 2,
        ("buttons", (63, 56, 0)): 2,
    }, metrics


def effects(root, check_lua=False):
    emitters = set()
    for data in resources(root, "sbk", 8):
        offset, _, count = unpack_from("<III", data, 0x18 + 0x30)
        for i in range(count):
            emitters.add(unpack_from("<I", data, 0x18 + offset + i * 24)[0])

    sounds = Counter()
    stops = Counter()
    scripts = []
    modes = Counter()
    blocks = Counter()
    distinct = set(resources(root, "vfx", 10113))
    assert len(distinct) == 1468
    for data in distinct:
        for i in range(data[28]):
            at = unpack_from("<I", data, 48 + i * 36)[0]
            tag = data[at:at + 3][::-1].decode("ascii")
            blocks[tag] += 1
            if tag == "snd":
                kind, length, a, b, c, d, gain = unpack_from("<if4If", data, at + 12)
                key = (((a * 33 + b) * 33 + c) * 33 + d) & 0xFFFFFFFF
                assert kind >= 0 and a == b == c == d and key in emitters
                sounds[key] += 1
                stops[kind, length > 0] += 1
            if tag == "elu":
                mode, length, *words = unpack_from("<If4I", data, at + 12)
                labels = unpack_from("<16s16s16s", data, at + 12 + 0x18)
                assert mode == 1 and abs(length - 0.4) < 1e-6
                assert len(set(words)) == 1
                scripts.append((name(data[:16]), words[0], tuple(map(name, labels))))
            if tag == "flr":
                modes[data[at + 12 + 0x10]] += 1
    assert len(sounds) == 311 and blocks["snd"] == 716
    assert stops == {(0, True): 290, (0, False): 3, (2, True): 333, (2, False): 90}
    assert scripts == [("aud_collision", 0xE7082DC4, ("aud_havok_start", "", ""))]
    if check_lua:
        paths = sorted(root.rglob("*_lua_*.bin"))
        assert len(paths) == 30
        for effect, key, labels in scripts:
            files = [p for p in paths if p.name.endswith(f"_lua_{key:08x}.bin")]
            assert len(files) == 1
            script = files[0].read_bytes()
            assert labels[0].encode() + b"\0" in script and b"GetImpactData\0" in script
            print("elu", effect, files[0].name, labels)
    print("snd mode and positive duration", dict(sorted(stops.items())))
    print("vfx", dict(sorted(blocks.items())))
    print("snd", len(sounds), "emitter keys, flr modes", dict(sorted(modes.items())))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--actions", action="store_true")
    parser.add_argument("--lua", action="store_true", help="check the elu link against Lua dumps")
    args = parser.parse_args()
    actions(args.root, args.actions)
    vibration(args.root)
    fonts(args.root)
    effects(args.root, args.lua)
