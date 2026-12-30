"""Cross-check PC 1.0.789.0 mesh instance fields and draw-list selection.

EARS_GF2_DIR=GAME python3 research/mesh_runtime.py MESH_DUMP [MATERIAL_DUMP]
MESH_DUMP and MATERIAL_DUMP are the output of doctor-toolkit dump
with --type mesh and --type material respectively.
See docs/formats/geometry.md §4.3.
"""
import argparse
from collections import Counter
from pathlib import Path
import struct

from exe_dis import Exe


def require(condition, label):
    if not condition:
        raise ValueError(label)


def check_code(exe):
    # The disk image, the relocated mesh and each instance use the same offsets.
    # In particular, 0x50 in a mesh points at records, 0x50 in a record points back.
    expected = {
        0x45A5F7: "mov dword ptr [esi + 0xc], ecx",
        0x45A5BE: "mov dword ptr [eax + 0x9c], ebx",
        0x45A41A: "or dword ptr [eax + 8], 0x402",
        0x45A423: "mov dword ptr [eax + 0x50], esi",
        0x45A45B: "mov dword ptr [eax + 0x54], ecx",
        0x459783: "mov dword ptr [ecx + 0x4c], eax",
        0x459C4B: "xor byte ptr [esi + 0x2d], 1",
        0x459C52: "mov byte ptr [esi + 0x2e], 0",
        0x459C65: "mov byte ptr [esi + 0x2e], 1",
        0x459CA8: "mov eax, dword ptr [edi + eax*4 + 0x64]",
        0x459D00: "mov ebx, dword ptr [edi + ecx*4 + 0x70]",
        0x459BB9: "mov edx, dword ptr [eax + ebx*4 + 0x78]",
        0x45AE43: "mov dword ptr [ebx + 0x80], esi",
        0x45AE49: "mov dword ptr [ebx + 0x84], ecx",
        0x45AE6F: "mov dword ptr [ebx + 0x88], edi",
        0x45AE75: "mov dword ptr [ebx + 0x8c], eax",
        0x45AD0B: "mov dword ptr [ebx + 0x90], esi",
        0x45AE96: "mov dword ptr [ebx + 0x94], esi",
        0x45B391: "cmp word ptr [esi + 0x2c], cx",
        0x45B402: "mov ecx, dword ptr [ebx + 0x94]",
        0x45B40E: "movzx ecx, word ptr [esi + 0x3a]",
        0x42D107: "test cl, 0x20",
        0x42D119: "test cl, 0xc",
        0x42D125: "cmp byte ptr [edi + 0x28], 0",
        0x42D132: "cmp byte ptr [edi + 4], 1",
        0x42D138: "test cl, 0x10",
        0x42D13D: "test ecx, 0x8000",
        0x42D14E: "shr ebx, 0xe",
        0x42D151: "and ebx, 4",
        0x42D164: "mov byte ptr [edi + 0x29], bl",
        0x99BB10: "test eax, 0x380000",
        0x99BB27: "call 0x99ac50",
        0x99BB80: "test dword ptr [ebp], 0x380000",
        0x99BBD5: "call 0x99aa70",
    }
    for at, text in expected.items():
        off = exe.off(at)
        ins = next(exe.md.disasm(exe.d[off:off + 15], at, count=1))
        require(f"{ins.mnemonic} {ins.op_str}" == text, f"{at:08X}: expected {text}")
    handlers = [0x42D1A8, 0x42D1A8, 0x42D22B, 0x42D1A8, 0x42D1A8, 0x42D25D, 0x42D256]
    for i, addr in enumerate(handlers):
        require(exe.u32(0x42D29C + 4 * i) == addr, f"list {i}")


def list_kind(flags, overlay, mesh_type):
    """0x42D104, after any changes to the flags due to visibility."""
    if flags & 0x20:
        return 6
    if flags & 0xC:
        return 3
    if overlay > 0:
        return 2
    if mesh_type == 1 or flags & 0x10:
        return 1
    if flags & 0x8000:
        return 5
    return 4 if flags & 0x10000 else 0


def survey(root):
    counts, kinds, bit = Counter(), Counter(), Counter()
    for path in root.rglob("*.bin"):
        data = path.read_bytes()
        header = struct.unpack_from("<64I", data)
        require(header[:3] == (0x4541474D, 42, 3), path)
        require(not any(header[10:13] + header[32:39]) and not header[14] >> 16, path)
        counts["meshes"] += 1
        for i in range(header[13]):
            offset = header[20] + i * 0xB0
            row = struct.unpack_from("<44I", data, offset)
            require(not any(row[19:24] + row[29:33] + row[38:40]), f"{path} record {i}")
            mesh_type, skin, flags = data[offset + 4], data[offset + 6], row[2]
            overlay = struct.unpack_from("<b", data, offset + 0x28)[0]
            key = list_kind(flags, overlay, mesh_type)
            require(key == list_kind(flags ^ 1, overlay, mesh_type), f"{path} record {i}")
            kinds[key] += 1
            if flags & 1:
                bit[key] += 1
            if row[11] & 0xFFFF:
                counts["rigid morph" if skin == 0 else "CPU skin morph"] += 1
    require(kinds, "no mesh records found")
    print(dict(counts))
    print("by raw flags", sorted(kinds.items()))
    print("with bit 0", sorted(bit.items()))


def survey_materials(root):
    masks = Counter()
    for path in root.rglob("*.bin"):
        with path.open("rb") as f:
            magic, version, name1, name2, _, flags = struct.unpack("<6I", f.read(24))
        require((magic, version) == (0x0AA0DEED, 19) and name1 == name2, path)
        masks[flags & 0x380000] += 1
    require(masks, "no materials found")
    print("material masks", {hex(k): masks[k] for k in sorted(masks)})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mesh", type=Path)
    parser.add_argument("material", type=Path, nargs="?")
    args = parser.parse_args()
    check_code(Exe())
    survey(args.mesh)
    if args.material:
        survey_materials(args.material)
