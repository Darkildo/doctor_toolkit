"""Which bits and fields of a PC mesh godfather2.exe looks at (geometry.md §4.4).

EARS_GF2_DIR=GAME python3 research/mesh_field_readers.py MESH_DUMP

MESH_DUMP is the output of doctor-toolkit dump --type mesh. The script checks
every instruction found to test the flags of a draw record (+0x08), that none
of them asks for bit 0x1, that the loader leaves the fields called unread
alone, and what the files of the game hold in those fields.
"""
import argparse
from collections import Counter
from pathlib import Path
import struct

from exe_dis import Exe
from mesh_runtime import require

# Every place found to use the flags of a record: static search and the
# debug-register runs of game-bench.md §146.1. The mask is what it asks for.
FLAG_READERS = {
    0x42D002: ("test eax, 0x803c", 0x803C),
    0x42D107: ("test cl, 0x20", 0x20),
    0x42D119: ("test cl, 0xc", 0xC),
    0x42D138: ("test cl, 0x10", 0x10),
    0x42D13D: ("test ecx, 0x8000", 0x8000),
    0x42D14E: ("shr ebx, 0xe", 0x10000),
    0x42D3F0: ("test al, 8", 8),
    0x42D408: ("test al, 0x10", 0x10),
    0x42D69E: ("test ecx, 0x803c", 0x803C),
    0x42D6B7: ("test ecx, 0x10000", 0x10000),
    0x42D6CC: ("test ecx, 0x10000", 0x10000),
    0x42D6E3: ("test dword ptr [esi + 8], 0x800", 0x800),
    0x42EF60: ("test byte ptr [esi + 8], 0x10", 0x10),
    0x42F2F4: ("test dword ptr [ebx + 8], 0x6000", 0x6000),
    0x42F57A: ("test al, 0x20", 0x20),
    0x42F582: ("test al, 0xc", 0xC),
    0x42F5AC: ("test al, 0x10", 0x10),
    0x42F5B0: ("test eax, 0x18000", 0x18000),
    0x42F5E5: ("test byte ptr [edi + 8], 2", 2),
    0x42F646: ("test byte ptr [edi + 8], 0xc", 0xC),
    0x459955: ("test dword ptr [ecx + 8], ebp", 0x4000),
    0x45996F: ("test dword ptr [ecx + 8], ebp", 0x4000),
    0x459C87: ("test byte ptr [edi + 8], 0x10", 0x10),
    0x459D73: ("test dword ptr [edi + 8], 0x4000", 0x4000),
    0x45A360: ("test byte ptr [ecx + 4], 0x10", 0x10),
    0x45A9AC: ("and edx, 0x4000", 0x4000),
    0x45B3C1: ("and ecx, 0x4000", 0x4000),
    0x4C78E3: ("test byte ptr [esi + 8], 2", 2),
    0x66E654: ("test dword ptr [ebx + 8], 0x4000", 0x4000),
    0x9CEE6D: ("test byte ptr [ebx + 8], 0x18", 0x18),
}
OTHER = {
    # The loader and the copy of a mesh change flags, never bit 0.
    0x45A41A: "or dword ptr [eax + 8], 0x402",
    0x45A4A4: "or dword ptr [eax + 8], 0x40",
    0x45A4BD: "and dword ptr [eax + 8], 0xffffefff",
    0x45B200: "or dword ptr [eax], 0x402",
    # A copy starts with the 0xC0 bytes of the header, counts of buffers are made anew.
    0x45ACC4: "rep movsd dword ptr es:[edi], dword ptr [esi]",
    0x45ACE7: "mov word ptr [ebx + 0x3c], cx",
    0x45ACEF: "mov word ptr [ebx + 0x40], cx",
    0x45ACF3: "mov word ptr [ebx + 0x42], cx",
    0x45AAD0: "movzx ecx, word ptr [esi + 0x44]",
    0x45AAD8: "movzx edx, word ptr [esi + 0x46]",
    0x45B195: "mov ecx, dword ptr [eax + 0x54]",
    0x45B218: "movss dword ptr [eax + 0xa4], xmm0",
    # Number of vertices and of primitives: skinning, morphs, sorted triangles.
    0x4597BA: "movzx edx, word ptr [ecx + 0x38]",
    0x459F04: "movzx edx, word ptr [esi + 0x38]",
    0x459CBC: "movzx edx, word ptr [edi + 0x3e]",
    0x66E923: "movzx eax, word ptr [ebx + 0x3e]",
    # +0x2A: below -1 the record is in no list.
    0x42D684: "cmp word ptr [esi + 0x2a], -2",
    0x42D5F0: "cmp word ptr [edi + 0x2a], -2",
    0x6124CC: "movaps xmm2, xmmword ptr [0x11f6890]",
}
LOADER = (0x45A2B0, 0x45A536)
# Offsets of the header the loader uses through ESI.
LOADER_HEADER = {0x0C, 0x24, 0x34, 0x3C, 0x3E, 0x48, 0x4C, 0x50, 0x68, 0x6C, 0x78, 0x7C, 0x9C}
TWO_UV_FORMATS = (0, 3, 8)


def text(exe, at):
    off = exe.off(at)
    ins = next(exe.md.disasm(exe.d[off:off + 15], at, count=1))
    return f"{ins.mnemonic} {ins.op_str}"


def check_code(exe):
    for at, (wanted, mask) in FLAG_READERS.items():
        require(text(exe, at) == wanted, f"{at:08X}: {text(exe, at)}")
        require(not mask & 1, f"{at:08X} asks for bit 0")
    for at, wanted in OTHER.items():
        require(text(exe, at) == wanted, f"{at:08X}: {text(exe, at)}")
    used, at = set(), LOADER[0]
    off = exe.off(at)
    for ins in exe.md.disasm(exe.d[off:off + LOADER[1] - at], at):
        if "[esi + 0x" in ins.op_str:
            used.add(int(ins.op_str.split("[esi + ")[1].split("]")[0], 16))
    require(used == LOADER_HEADER, f"loader: {sorted(map(hex, used))}")
    print(len(FLAG_READERS), "readers of the flags, none asks for bit 0x1")


def survey(root):
    formats, flagged, counts, two, unique = Counter(), Counter(), Counter(), Counter(), {}
    for path in root.rglob("*.bin"):
        data = path.read_bytes()
        header = struct.unpack_from("<48I", data)
        vertex, index = header[16 - 1] & 0xFFFF, header[16 - 1] >> 16
        gpu_v, gpu_i, cpu_v, cpu_i = struct.unpack_from("<4H", data, 0x40)
        cpu = [sum(data[table + 0x10 * i + 0xB] & 1 for i in range(n)) for table, n in ((header[26], vertex), (header[27], index))]
        counts["meshes"] += 1
        counts["+0x44, +0x46 = CPU buffers"] += [cpu_v, cpu_i] == cpu
        counts["+0x40, +0x42 = the others"] += (gpu_v, gpu_i) == (vertex - cpu[0], index - cpu[1])
        for i in range(header[13]):
            at = header[20] + 0xB0 * i
            kind, layout, flags = data[at + 4], data[at + 7], struct.unpack_from("<I", data, at + 8)[0]
            formats[layout] += 1
            flagged[layout] += flags & 1
            counts["records"] += 1
            counts["+0x2A = 0xFFFE"] += data[at + 0x2A:at + 0x2C] == b"\xfe\xff"
            counts["+0xA0 = 1, 1, 1, 1"] += struct.unpack_from("<4f", data, at + 0xA0) == (1, 1, 1, 1)
            if layout in TWO_UV_FORMATS:
                two["with bit 0x1" if flags & 1 else "without"] += 1
                two["skinned" if kind == 1 else "static"] += 1
                unique[data[at + 0x0C:at + 0x20], path.stem.split("_")[-1]] = 1
    print(dict(counts))
    print("records by format", sorted(formats.items()))
    print("with bit 0x1     ", sorted((k, v) for k, v in flagged.items() if v))
    print("two UV sets", dict(two), "different meshes", len(unique))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("mesh", type=Path)
    args = parser.parse_args()
    check_code(Exe())
    survey(args.mesh)
