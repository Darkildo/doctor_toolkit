#!/usr/bin/env python3
"""Who names the effects (`vfx`) and animation banks (`bnk`) that no resource
refers to by id.

Run on the PC 1.0.789.0 data (0.6 GB of dumps):
    for t in vfx bnk dlg trinity_seq_master simgroup metamodel graph \\
             bricknmortarres trb grt material partsdb lua ism; do
        doctor-toolkit dump --type $t -o DUMP GAME
    done
    EARS_GF2_DIR=GAME python3 research/name_references.py DUMP

An effect is found by its name: 16 bytes in its header (docs/formats/vfx.md §3).
Another effect names it with the same 16 bytes, a clip event, a cutscene
command (`NAME.vfx`), an object or the exe with text. A name nested only in
effects nobody reaches does not count. A bank is found by the name of its
clip: the command of a cutscene and the clip list of a dialogue hold it.
"""
from collections import Counter, defaultdict
from pathlib import Path
import os
import re
import struct
import sys

ALPHABET = " abcdefghijklmnopqrstuvwxyz0123456789 _."  # 1-based, 0 ends the name
TEXT = re.compile(rb"[A-Za-z0-9_][A-Za-z0-9_ .]{2,}")
CLIP = re.compile(rb"_{4,}([A-Za-z][A-Za-z0-9_]{4,})\0")


def sdbm(text):
    h = 0
    for c in text.lower().encode():
        h = (c + h * 65599) & 0xFFFFFFFF
    return h


def effect_name(raw):
    """The name in 16 bytes. Of a name longer than 23 letters only the SDBM of
    the whole and the last 15 letters are stored: 8 digits and the letters."""
    for i, c in enumerate(raw):
        if c == 0:
            return raw[:i].decode("latin1").lower()
        if c >= 0x80:
            head = ALPHABET[c - 0x80] if c < 0x80 + len(ALPHABET) else "?"
            for k in range(i + 1, 15, 2):
                w = struct.unpack_from("<H", raw, k)[0]
                head += "".join(ALPHABET[x] for x in (w % 40, w // 40 % 40, w // 1600) if 0 < x < 40)
            return (head + raw[:i].decode("latin1")).lower()
    return raw.decode("latin1").lower()


def stored(name):
    return f"{sdbm(name):08x}{name[-15:]}" if len(name) > 23 else name


def words(data):
    return {m[0].decode("latin1").lower().strip() for m in TEXT.finditer(data)}


def ids_in(data):
    return set(struct.unpack(f"<{len(data) // 4}I", data[: len(data) // 4 * 4]))


def main(dump, exe):
    effects, nested, clips = defaultdict(dict), defaultdict(set), {}
    ids, text = set(), Counter()
    named = defaultdict(set)  # text -> types
    cutscenes, dialogues, banks = [], defaultdict(bytes), {}
    files = []
    for f in sorted(dump.rglob("*.bin")):
        stream = f.parent.relative_to(dump).as_posix()
        if stream.startswith(("_toolkit", "_doctor_toolkit")):
            continue
        index, kind, rid = f.stem.split("_", 1)[0], *f.stem.split("_", 1)[1].rsplit("_", 1)
        files.append(kind)
        data = f.read_bytes()
        rid = int(rid.split(".")[0][:8], 16)
        if kind == "vfx":
            effects[stream][index] = (rid, effect_name(data[:16]))
            nested[stream, index] = {effect_name(data[k : k + 16]) for k in range(0x30, len(data) - 15, 4)}
        elif kind == "bnk":
            clips[stream, index] = {m[1].decode().lower() for m in CLIP.finditer(data)}
            banks[stream, index] = rid
            for w in words(data):
                named[w].add(kind)
        else:
            for w in words(data):
                named[w].add(kind)
            if kind == "trinity_seq_master":
                cutscenes.append(data.lower())
            elif kind == "dlg":
                dialogues[stream] += data.lower()
        if kind != "bnk":
            ids |= ids_in(data)
    cutscene = b"\n".join(cutscenes)
    code = {stored(w) for w in words(exe)} | {stored(w[1:]) for w in words(exe)}
    stems = {stored(w.removesuffix(".vfx")): t for w, t in named.items()}
    formats = []
    for m in re.finditer(rb"[\x20-\x7e]{4,}", exe):
        t = m[0].decode().lower().split("\\")[-1].lstrip("@$")
        letters = re.sub(r"%\d*[a-z]", "", t)
        if "%" in t and " " not in t and re.search("[a-z]{2}", letters) and len(letters) > 2:
            r = re.sub(r"%\d*[dui]", r"\\d+", re.escape(t))
            formats.append(re.compile(re.sub(r"%s", "[a-z0-9_]+", r) + r"\Z"))

    def direct(rid, name):
        if rid in ids:
            return "id in a resource"
        if f"{name}.vfx".encode() in cutscene:
            return "cutscene command"
        if name in stems:
            return "text in " + "/".join(sorted(stems[name]))
        if name in code:
            return "text in the exe"
        if any(r.match(name) for r in formats):
            return "format string in the exe"
        return None

    print("resources", dict(Counter(files)))
    count, left = Counter(), []
    for stream, group in effects.items():
        why = {i: direct(*v) for i, v in group.items()}
        by_name = defaultdict(list)
        for i, (_, n) in group.items():
            by_name[n].append(i)
        todo = [i for i, w in why.items() if w]
        while todo:
            for n in nested[stream, todo.pop()]:
                for j in by_name.get(n, ()):
                    if not why[j]:
                        why[j] = "nested in a found effect"
                        todo.append(j)
        for i, w in why.items():
            count[w or "NOT FOUND"] += 1
            if not w:
                left.append(f"{stream}#{int(i)} {group[i][1]}")
    print("effects", sum(count.values()))
    for w, n in count.most_common():
        print(f"  {n:6} {w}")
    print("  not found:", *left, sep="\n    ")
    count, left = Counter(), []
    for key, names in clips.items():
        if banks[key] in ids:
            w = "id in a resource"
        elif any(n.encode() in cutscene for n in names):
            w = "clip in a cutscene command"
        elif any(n.encode() in dialogues[key[0]] for n in names):
            w = "clip in the dlg of its stream"
        else:
            w = "NOT FOUND"
            left.append(f"{key[0]}#{int(key[1])} {sorted(names)[:3]}")
        count[w] += 1
    print("banks", sum(count.values()))
    for w, n in count.most_common():
        print(f"  {n:6} {w}")
    print("  not found:", *left, sep="\n    ")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(Path(sys.argv[1]), (Path(os.environ["EARS_GF2_DIR"]) / "godfather2.exe").read_bytes())
