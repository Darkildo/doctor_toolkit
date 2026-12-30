#!/usr/bin/env python3
"""Where the game asks Direct3D 9 for instances, and which vertex shaders could take them.

    EARS_GF2_DIR=<game dir> python3 research/render_instancing.py

Two lists from godfather2.exe (PC 1.0.789.0), which is only read:

- every call of the stream setter 0x0060C8D0 and of the vertex allocator
  0x0060CD00 with a stream frequency that is not a plain zero: 0x40000000 is
  D3DSTREAMSOURCE_INDEXEDDATA, 0x80000000 is D3DSTREAMSOURCE_INSTANCEDATA;
- the vertex shaders by the matrix they place a mesh with: a constant for
  the whole draw, or something picked for each vertex (relative addressing).

Needs capstone. See docs/analysis/renderer.md §12.3, game-bench.md §156.2.
"""
import os
import struct
from collections import defaultdict
from pathlib import Path

from capstone import CS_ARCH_X86, CS_MODE_32, Cs

from d3d9_shaders import all_shaders, rtype
from exe_xrefs import Exe

SETTER, ALLOCATOR = 0x0060C8D0, 0x0060CD00
# The argument with the frequency, counted from the last push.
FREQUENCY = {SETTER: 5, ALLOCATOR: 3}
MODEL = ('Model', 'ModelViewProj', 'ModelViewRot', 'ModelView', 'TranslationViewProj', 'model2screen')


def calls(exe, target):
    code, base = exe.code, exe.tb
    for i in range(len(code) - 5):
        if code[i] == 0xE8 and base + i + 5 + struct.unpack_from('<i', code, i + 1)[0] == target:
            yield base + i


def pushes(exe, md, site):
    """Pushed operands before a call, the last first; the start with the most of them wins."""
    best = []
    for back in range(24, 72):
        found, end = [], None
        for ins in md.disasm(exe.code[site - back - exe.tb:site - exe.tb], site - back):
            end = ins.address + ins.size
            if ins.mnemonic == 'push':
                found.append(ins.op_str)
            elif ins.mnemonic in ('call', 'ret', 'jmp', 'int3'):
                found = []
        if end == site and len(found) > len(best):
            best = found
    return best[::-1]


def shaders(path):
    groups = defaultdict(int)
    total = 0
    for s in all_shaders(path.read_bytes()):
        if s.ps:
            continue
        total += 1
        relative = {q & 0x7FF for t, words in s.tokens if t & 0xFFFF not in (31, 47, 48, 81)
                    for q in words[1:] if q & 1 << 13 and rtype(q) == 2}
        arrays = {name for name, (kind, start, count, _) in s.ctab.items()
                  if kind == 2 and any(start <= r < start + count for r in relative)}
        placed = [name for name in MODEL if name in s.ctab]
        groups['+'.join(placed) or '-', ','.join(sorted(arrays)) or '-'] += 1
    return total, groups


def main():
    exe = Exe()
    md = Cs(CS_ARCH_X86, CS_MODE_32)
    for target in (SETTER, ALLOCATOR):
        sites = list(calls(exe, target))
        print(f'{target:08X}: {len(sites)} calls')
        for site in sites:
            args = pushes(exe, md, site)
            n = FREQUENCY[target]
            value = args[n - 1] if len(args) >= n else '?'
            if value != '0':
                print(f'  {site:08X} frequency {value}')
    total, groups = shaders(Path(os.environ['EARS_GF2_DIR'], 'godfather2.exe'))
    print(f'{total} vertex shaders: matrix of the mesh / constants picked for each vertex')
    for (matrix, arrays), n in sorted(groups.items(), key=lambda kv: -kv[1]):
        print(f'  {n:3} {matrix} / {arrays}')


if __name__ == '__main__':
    main()
