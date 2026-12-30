#!/usr/bin/env python3
"""Check Lua stream and vehicle paths in godfather2.exe PC 1.0.789.0.

    EARS_GF2_DIR=GAME python3 research/lua_units.py

Requires capstone. These checks cover static sites, not runtime dispatch.
See docs/analysis/lua-api.md sections 5 and 7.
"""
import hashlib
import math
import struct

from exe_dis import Exe, SHA256


def check():
    exe = Exe()
    if hashlib.sha256(exe.d).hexdigest() != SHA256:
        raise ValueError('expected game PC 1.0.789.0')

    def at(va, *sequence):
        off = exe.off(va)
        for ins, expected in zip(exe.md.disasm(exe.d[off:off+128], va, len(sequence)),
                                 sequence, strict=True):
            actual = f'{ins.mnemonic} {ins.op_str}'.strip()
            if actual != expected:
                raise ValueError(f'{ins.address:08X}: {actual} != {expected}')
            print(f'{ins.address:08X}', actual)

    def number(va, fmt, value):
        x, = struct.unpack_from('<' + fmt, exe.d, exe.off(va))
        if not math.isclose(x, value, rel_tol=1e-7):
            raise ValueError(f'{va:08X}: {x} != {value}')
        print(f'{va:08X}', x)

    # Offset, distinct from the double-precision delay at +0x100.
    at(0x437830, 'call 0x458d10')
    at(0x458D9E, 'call 0x458110')
    at(0x458209, 'mov byte ptr [esi + 0x15c], cl')
    at(0x458218, 'movss dword ptr [esi + 0x160], xmm0')
    at(0x457D6E, 'cmp byte ptr [esi + 0x15c], 0', 'je 0x457df4',
       'movss xmm0, dword ptr [esi + 0x160]')
    at(0x457D8E, 'call 0x427180', 'fild dword ptr [esi + 0x1e4]')
    at(0x457DC3, 'cvtps2pd xmm0, xmm0')
    at(0x457DCE, 'fild dword ptr [esi + 0x1e4]')
    at(0x457DDE, 'fmul qword ptr [0xe446c8]', 'fadd dword ptr [esp + 8]')
    at(0x458A51, 'fild dword ptr [esi + 0x1e4]')
    at(0x458A61, 'fmul dword ptr [0xe2e210]')
    number(0xE446C8, 'd', 0.001)
    number(0xE2E210, 'f', 0.001)

    # Both fading calls share the countdown in frame seconds.
    at(0x4379A1, 'call 0x458370')
    at(0x458486, 'call 0x4584f0', 'mov byte ptr [esi + 0xe0], 1')
    at(0x437EDC, 'call 0x4584f0')
    at(0x458656, 'movss dword ptr [edi + 0xf0], xmm0')
    at(0x4577DF, 'movss xmm5, dword ptr [esi + 0xf0]')
    at(0x4578BC, 'subss xmm5, dword ptr [0x1206800]', 'movss dword ptr [esi + 0xf0], xmm5')
    at(0x437978, 'movss xmm0, dword ptr [0xe2b050]')
    at(0x437EA9, 'movss xmm0, dword ptr [0xe2b050]')
    number(0xE2B050, 'f', 100.)
    number(0xE4458C, 'f', 100000.)

    # Vehicle and VehicleDamageComponent method tables.
    vehicle = 0xD759C0
    damage = 0xD754B0
    at(0x8808F5, 'mov eax, dword ptr [edx + 0x1a8]')
    number(vehicle + 0x1A8, 'I', 0x875E10)
    number(vehicle + 0x1B0, 'I', 0x85EDD0)
    at(0x875E12, 'mov edx, dword ptr [eax + 0x1b0]', 'call edx', 'fmul dword ptr [0xe4486c]')
    number(0xE4486C, 'f', 2.23636365)
    at(0x880AA0, 'mov eax, dword ptr [edx + 0xc0]')
    at(0x880AB0, 'mov eax, dword ptr [edx + 0xc4]', 'mov ecx, esi', 'call eax',
       'fdivr dword ptr [esp + 4]')
    at(0x68A930, 'push 0x685c80', 'push 0x49dd9b82')
    at(0x685C90, 'call 0x85aa90')
    at(0x85AA9E, 'call 0x9af100')
    at(0x85AACF, 'mov dword ptr [esi], 0xd754b0')
    for i, method in enumerate([0x875600, 0x875630]):
        slot, getter = 0x28 + 4*i, 0x85ACC0 + 16*i
        number(vehicle + 0xC0 + 4*i, 'I', method)
        at(method + 10, 'mov ecx, dword ptr [ecx + 0x7c0]', 'mov eax, dword ptr [ecx]',
           f'mov edx, dword ptr [eax + {slot:#x}]')
        number(damage + slot, 'I', getter)
        at(getter, f'fld dword ptr [ecx + {16 + 4*i:#x}]', 'ret')


if __name__ == '__main__':
    check()
