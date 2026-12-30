#!/usr/bin/env python3
"""Check the two vehicle bullet paths for PC 1.0.789.0.

EARS_GF2_DIR=<game dir> python3 research/vehicle_damage.py
Uses capstone and the local executable. See docs/analysis/combat-ai.md §7.
"""
from hashlib import sha256
import sys

from exe_dis import Exe, SHA256


def check():
    exe = Exe()
    assert sha256(exe.d).hexdigest() == SHA256
    assert [pc for kind, pc in exe.xref(0x8001E0) if kind == 'call'] == [0x736A1C, 0x79D1E2]
    assert exe.u32(0xD93660 + 0x1C) == 0x9B1870
    # The two paths precede the damage component’s health update.
    instructions = {
        0x79C24C: 'movss dword ptr [esi + 0x2004], xmm0',
        0x79D1E2: 'call 0x8001e0',
        0x736A14: 'call 0x733ac0', 0x736A1C: 'call 0x8001e0',
        0x733ACA: 'mov eax, dword ptr [edi + 0x3c]',
        0x733ACF: 'mov ecx, 2', 0x733AD6: 'cmp dword ptr [edi + 0x30], ecx',
        0x733AD9: 'jne 0x733c75',
        0x733ADF: 'mov edx, dword ptr [esi + 0x68c]', 0x733AE5: 'shr edx, 2',
        0x733AEC: 'movss xmm0, dword ptr [esi + 0x1fa4]',
        0x733AF4: 'mov dword ptr [esi + 0x1fb0], ecx',
        0x733B0D: 'mov ecx, dword ptr [esi + 0x670]', 0x733B13: 'shr ecx, 2',
        0x733B1A: 'movss xmm0, dword ptr [esi + 0x1fa8]',
        0x733B22: 'mov dword ptr [esi + 0x1fb0], 3',
        0x733B3B: 'mov edx, dword ptr [esi + 0x6b8]', 0x733B41: 'shr edx, 2',
        0x733B48: 'movss xmm0, dword ptr [esi + 0x1fac]',
        0x733B50: 'mov dword ptr [esi + 0x1fb0], 4',
        0x80030C: 'cmp dword ptr [esi + 0x30], 2', 0x800310: 'jne 0x800428',
        0x800316: 'mov eax, dword ptr [0x1131040]', 0x80031E: 'call 0x43b870',
        0x800323: 'mov ecx, dword ptr [ebp + 0x8e0]', 0x800329: 'shr ecx, 4',
        0x80032C: 'test cl, 1', 0x800331: 'je 0x80039f',
        0x80033E: 'push 0x383225a1', 0x800349: 'call edx',
        0x80034D: 'je 0x800355', 0x800353: 'jne 0x800376',
        0x800355: 'cmp edi, ebx', 0x800357: 'je 0x80039f',
        0x80035B: 'call 0x6eb940', 0x800362: 'je 0x80039f',
        0x6EB940: 'mov eax, dword ptr [ecx + 0x1c]', 0x6EB945: 'je 0x6eb954',
        0x6EB947: 'add eax, -0x48', 0x6EB94E: 'setne cl',
        0x800366: 'mov edx, dword ptr [eax + 0x1c]', 0x800369: 'push 0x100',
        0x800370: 'call edx', 0x800374: 'je 0x80039f',
        0x9B1870: 'mov eax, dword ptr [ecx + 0x48]', 0x9B1873: 'and eax, dword ptr [esp + 4]',
        0x9B1EAD: 'push 0x383225a1', 0x9B1EC9: 'or dword ptr [esi + 0x48], 0x100',
        0x800376: 'mov eax, dword ptr [0x12233a0]', 0x80037B: 'mov ecx, dword ptr [eax + 4]',
        0x80037E: 'mov eax, dword ptr [ecx]', 0x800384: 'add eax, 0xffffe0d0',
        0x80038D: 'movss xmm0, dword ptr [eax + 0x2004]',
        0x800395: 'mulss xmm0, dword ptr [esi + 0x2c]',
        0x80039A: 'movss dword ptr [esi + 0x2c], xmm0',
        0x88087C: 'call 0x7ff880', 0x7FF880: 'mov eax, dword ptr [ecx + 0x1e40]',
        0x7FF88A: 'add eax, -0x48', 0x880885: 'mov esi, dword ptr [eax + 0x980]',
        0x87C05D: 'mov ecx, dword ptr [esi + 0x2b0]', 0x87C067: 'add ecx, -0x48',
    }
    for pc, expected in instructions.items():
        offset = exe.off(pc)
        ins = next(exe.md.disasm(exe.d[offset:offset + 16], pc))
        actual = f'{ins.mnemonic} {ins.op_str}'
        assert actual == expected, (hex(pc), actual, expected)
    print(f'{len(instructions)} instructions checked, Player and NPCCrewComponent paths to Player.112')


if __name__ == '__main__':
    if len(sys.argv) != 1 or not __debug__:
        sys.exit(__doc__)
    check()
