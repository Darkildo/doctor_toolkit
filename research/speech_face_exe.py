#!/usr/bin/env python3
"""Check the code of the speaking face and of the language choice in GF2 PC 1.0.789.0.

EARS_GF2_DIR=... python3 research/speech_face_exe.py

Read only. Prints the numbers of the jaw animation. See docs/formats/dialogues.md
§4 and §5.2, docs/analysis/game-bench.md §144.6 and §144.7.
"""
import struct

from exe_dis import Exe

CODE = {
    # face clip or jaw animation
    0x006FD21D: "call    0x7f5860",
    0x007F589C: "mov     byte ptr [ecx + 0xa56], 1",
    0x007F58B3: "mov     byte ptr [ecx + 0xa56], 0",
    0x00807F30: "cmp     byte ptr [esi + 0xa56], 0",
    0x006FD2F4: "call    0x7f58b0",
    0x007FB65C: 'push    0xd5788c  ; "m_mandible"',
    0x007FB680: "lea     ecx, [esi + 0xfa0]",
    # Locale -> numbers of the voice and text languages
    0x00931FD4: 'push    0xd897f0  ; "Locale"',
    0x0093203C: "call    0x602ff0",
    0x00932046: "call    0x602fd0",
    0x00932054: "call    0x604540",
    0x00932098: "call    0x604360",
    0x00604554: "mov     dword ptr [ecx + 0x40], eax",
    0x00604383: "mov     dword ptr [ebp + 0x3c], ebx",
    # flag 0x01 of an smb entry -> folder of the voice language
    0x004A8496: "and     al, 1",
    0x004A863F: "mov     edx, dword ptr [0x1217f8c]",
}


def main():
    exe = Exe()
    for va, text in CODE.items():
        got = exe.dis(va, 1)[0]
        assert got == "%08X  %s" % (va, text), got

    def f(va):
        return struct.unpack("<f", struct.pack("<I", exe.u32(va)))[0]

    short, long_, base = f(0x00D58CBC), f(0x00D5F414), f(0x00D5C454)
    print("syllable, s: %.2f..%.2f or %.2f..%.2f" % (base, base + short, base, base + long_))
    print("jaw, degrees: %.1f..%.1f" % (f(0x00D5EFE4), f(0x00D5EFE4) + f(0x00D5779C)))
    print("pause, s: %.2f between words, %.2f between groups" % (base, f(0x00D5F520)))
    print("Locale is read by:", exe.xref(0x00931FB0))
    print("code matches at", len(CODE), "addresses")


if __name__ == "__main__":
    main()
