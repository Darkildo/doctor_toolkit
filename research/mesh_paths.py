"""Cross-check PC mesh ids from DAE directories and variable lookup keys.

Run doctor-toolkit dump --type TYPE --output OUT/TYPE GAME for
treemodel, mesh, metamodel and variabledictionary, then:
EARS_GF2_DIR=GAME python3 research/mesh_paths.py OUT
"""
import argparse
from collections import Counter, defaultdict
from pathlib import Path
import struct

from exe_dis import Exe


def sdbm(text):
    result = 0
    for byte in text.lower():
        result = (65599 * result + byte) & 0xFFFFFFFF
    return result


def u32(data, at):
    return struct.unpack_from("<I", data, at)[0]


def name(data, at):
    p = u32(data, at)
    return data[p:data.index(b"\0", p)]


def mesh_paths(root):
    trees = {}
    for path in (root / "treemodel").rglob("*.bin"):
        dae = name(path.read_bytes(), 28)
        if sdbm(dae) != int(path.stem.split("_")[-1], 16):
            raise ValueError(path)
        trees[sdbm(dae)] = dae.rsplit(b"\\", 1)[0]
    directories = set(trees.values())
    paths, images = {}, Counter()
    files = 0
    for path in (root / "mesh").rglob("*.bin"):
        data = path.read_bytes()
        files += 1
        tail = b"\\" + name(data, 0x20) + b".dae"
        key = int(path.stem.split("_")[-1], 16)
        for directory in directories:
            if sdbm(directory + tail) == key:
                if paths.setdefault(key, directory + tail) != directory + tail:
                    raise ValueError(path)
                images[key] += 1
    links = Counter()
    for path in (root / "metamodel").rglob("*.bin"):
        data = path.read_bytes()
        off = u32(data, 0x34)
        count = struct.unpack_from("<H", data, 0x58)[0]
        refs = [struct.unpack_from("<2I", data, off + i * 32 + 8) for i in range(count)]
        local = {trees[k] for tag, k in refs if tag == 0xCDB9D42B}
        for tag, k in refs:
            if tag == 0x01961BED and k in paths and paths[k].rsplit(b"\\", 1)[0] in local:
                links[k] += 1
    if not paths or not links:
        raise ValueError("no matching meshes or metamodel references")
    print("tree directories", len(directories), "mesh files", files)
    print("mesh ids", len(paths), "images", sum(images.values()))
    print("mesh ids with a sibling treemodel", len(links), "references", sum(links.values()))
    for key in sorted(paths):
        print(f"{key:08X}", images[key], links[key], paths[key].decode("ascii"))


def variable_keys(root, exe):
    # First lookup is by stored id, second by case-insensitive name.
    checks = {
        0x44242F: "mov edi, dword ptr [esi - 0xc]",
        0x442440: "cmp dword ptr [edx], edi",
        0x442480: "call 0x4dafd0",
        0x442488: "mov dword ptr [edi + 4], eax",
        0x4424D3: "call 0x4dafd0",
        0x44213F: "call 0x4dafd0",
        0x442155: "add ecx, 4",
        0x442158: "cmp dword ptr [ecx], edi",
        0x44215A: "je 0x442168",
    }
    for addr, text in checks.items():
        p = exe.off(addr)
        ins = next(exe.md.disasm(exe.d[p:p + 15], addr, count=1))
        if f"{ins.mnemonic} {ins.op_str}" != text:
            raise ValueError(hex(addr))
    names, keys = defaultdict(list), set()
    for path in (root / "variabledictionary").rglob("*.bin"):
        data = path.read_bytes()
        for i in range(u32(data, 4)):
            p = 8 + 16 * i
            k, flags = struct.unpack_from("<2I", data, p)
            names[name(data, p + 12)].append((k, flags))
            keys.add(k)
    if not keys:
        raise ValueError("no variables")
    print("variable ids", len(keys), "names", len(names), "lookup ids", len(set(map(sdbm, names))))
    for word, rows in sorted(names.items()):
        if len(rows) > 1:
            print(word.decode("ascii"), f"{sdbm(word):08X}", sorted((f"{k:08X}", f) for k, f in rows))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    folder = parser.parse_args().root
    mesh_paths(folder)
    variable_keys(folder, Exe())
