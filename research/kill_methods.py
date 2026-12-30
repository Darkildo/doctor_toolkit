#!/usr/bin/env python3
"""Check NPC kill flags against PC 1.0.789.0 and the names of score events.

EARS_GF2_DIR=GAME python3 research/kill_methods.py SCORE.bin
Use the uncompressed score resource from gf2/globals_global (index 2601).
See docs/analysis/interactions.md §4.
"""
import argparse
from pathlib import Path
import struct

from exe_dis import Exe


def require(got, expected, label):
    if got != expected:
        raise ValueError(f"{label}: expected {expected!r}, found {got!r}")


def score_names(data):
    def u32(at):
        return struct.unpack_from("<I", data, at)[0]

    require(u32(0), 10, "score version")
    events = {u32(u32(0x1C) + i * 8) for i in range(u32(12))}
    names = {}
    for i in range(u32(0x24)):
        pos = u32(0x28) + i * 8
        if u32(pos) in events:
            start = u32(0x38) + u32(pos + 4)
            names[u32(pos)] = data[start:data.index(0, start)].decode("ascii")
    return names


def check(exe, names):
    def ins(at, expected):
        off = exe.off(at)
        code = next(exe.md.disasm(exe.d[off:off + 15], at, count=1))
        require(f"{code.mnemonic} {code.op_str}", expected, f"{at:08X}")

    # The death handler takes a pointer 0x394 bytes into the NPC.
    ins(0x73312F, "lea ecx, [edi - 0x394]")
    ins(0x733135, "call 0x72c050")
    ins(0x733A84, "push 1")
    ins(0x733A88, "call 0x72c050")
    ins(0x73334C, "push 0x38")
    ins(0x733350, "call 0x72c050")
    for bit, site in [(3, 0x733247), (10, 0x733357), (11, 0x733320),
                      (24, 0x733237), (55, 0x73333B), (57, 0x73336E),
                      (58, 0x7334A2), (61, 0x733093), (62, 0x7C522A)]:
        offset = 0x2188 + (bit // 32) * 4 - (0 if bit == 62 else 0x394)
        mask = 1 << (bit % 32)
        literal = str(mask) if mask < 10 else hex(mask)
        ins(site, f"or dword ptr [edi + {offset:#x}], {literal}")
    # Player as damage source, armed and holding an Item with field 2 == 1.
    ins(0x73309D, "mov eax, dword ptr [ebp + 0xc]")
    ins(0x7330C5, "push 0x383225a1")
    ins(0x7330D8, "mov ebx, eax")
    ins(0x73313A, "lea ebp, [edi - 0x394]")
    ins(0x7331C9, "mov eax, dword ptr [ebx + 0x74c]")
    ins(0x7331D3, "add eax, -0x48")
    ins(0x7331D8, "mov ecx, dword ptr [ebx + 0x8e0]")
    ins(0x7331DE, "shr ecx, 0xa")
    ins(0x7331E6, "cmp byte ptr [eax + 0x1a8], 1")
    ins(0x7331F3, "cmp dword ptr [edx + 0x30], 2")
    ins(0x7331F9, "movzx eax, byte ptr [eax + 0x1ad]")
    ins(0x733200, "add eax, -0x14")
    ins(0x733203, "cmp eax, 4")
    ins(0x733206, "ja 0x733228")
    ins(0x733208, "jmp dword ptr [eax*4 + 0x7334c8]")
    for i, bit in enumerate((20, 21, 22, 23, 19)):
        start = exe.u32(0x7334C8 + i * 4)
        ins(start, f"push {bit:#x}")
        if start + 2 != 0x733221:
            ins(start + 2, "jmp 0x733221")
    ins(0x733221, "mov ecx, ebp")
    ins(0x733223, "call 0x72c050")

    # Item fields 2, 3 and 7 choose the execution. The two TOMMYGUN
    # pairs have identical score events, but distinct item type checks.
    for i, start in [(2, 0x706D49), (3, 0x706D60), (7, 0x706D96)]:
        require(exe.u32(0x707198 + 4 * i), start, f"Item {i} reader")
    ins(0x706D55, "mov byte ptr [esi + 0x1a8], al")
    ins(0x706D6F, "mov edx, dword ptr [edx + 0x18c]")
    ins(0x706DA2, "mov byte ptr [esi + 0x1aa], cl")
    ins(0x7B1A59, "mov esi, ecx")
    ins(0x7B1A63, "mov edi, dword ptr [esi + 0x58]")
    ins(0x7B1A6E, "lea eax, [ecx - 0x31]")
    ins(0x7B1A85, "jmp dword ptr [eax*4 + 0x7b3d94]")
    for action, addr in [(0x4E, 0x7B230E), (0x67, 0x7B26D8)]:
        require(exe.u32(0x7B3D94 + 4 * (action - 0x31)), addr, "hold action")
        ins(addr + 2, "call 0x7ab710")
    ins(0x7B2383, "test ebp, ebp")
    ins(0x7B2552, "test ebp, ebp")
    ins(0x7B2319, "call 0x7ab1f0")
    ins(0x7AB203, "jmp 0x800a90")
    ins(0x800AB2, "cmp byte ptr [edx + 0x1a8], 1")
    ins(0x7B232B, "call 0x7ab230")
    ins(0x7AB233, "jmp 0x800be0")
    ins(0x800BFF, "mov al, byte ptr [edx + 0x1ad]")
    ins(0x7B2338, "mov cl, byte ptr [edi + 0x1b8c]")
    ins(0x7B2340, "jne 0x7b250c")
    ins(0x7B250C, "cmp cl, 1")
    for start in (0x7B2346, 0x7B2515):
        ins(start, "mov esi, dword ptr [esi + 0x74]")
        ins(start + 3, "cmp esi, 0xd")
        ins(start + 32, "cmp esi, 0xe")
    ins(0x7B2396, "cmp al, 0x15")
    ins(0x7B239C, "sete cl")
    ins(0x7B239F, "sub cl, 1")
    ins(0x7B23A2, "and cl, 0xec")
    ins(0x7B23A5, "add cl, 0x16")
    ins(0x7B23A8, "mov byte ptr [edi + 0x1e08], cl")
    ins(0x7B2565, "cmp al, 0x15")
    ins(0x7B2567, "sete al")
    ins(0x7B256A, "sub al, cl")
    ins(0x7B256C, "and al, 0xec")
    ins(0x7B256E, "add al, 0x17")
    ins(0x7B2570, "mov byte ptr [edi + 0x1e08], al")
    for pose, (group, start, auto, rifle, alt) in enumerate((
        (0x7B238B, 0x7B23C4, 0x7B241E, 0x7B2406, 0x7B23EE),
        (0x7B255A, 0x7B2590, 0x7B25EA, 0x7B25D2, 0x7B25BA),
    )):
        ins(group, "mov cl, byte ptr [ebp + 0x1aa]")
        ins(group + 6, "cmp cl, 1")
        ins(group + 9, f"jne {start - 9:#x}")
        ins(start - 9, "cmp cl, 2")
        ins(start + 18, f"mov byte ptr [edi + 0x1e08], {4 + pose}")
        ins(start, "movzx eax, al")
        # Successive differences split type 22, type 24 and type 33.
        for n, (delta, branch, code) in enumerate(((22, auto, 24), (2, rifle, 20), (9, alt, 26))):
            ins(start + 3 + n * 5, "sub eax, " + (hex(delta) if delta >= 10 else str(delta)))
            ins(start + 6 + n * 5, f"je {branch:#x}")
            ins(branch, f"mov byte ptr [edi + 0x1e08], {code + pose:#x}")
    ins(0x7B270B, "mov al, byte ptr [edi + 0x1e08]")
    for base, pairs in [
        (0x7B2711, [(2, 41), (4, 45), (3, 42), (5, 46)]),
        (0x7B2A05, [(20, 39), (21, 40), (22, 43), (23, 44),
                    (24, 47), (25, 48), (26, 49), (27, 50)]),
    ]:
        for i, (code, bit) in enumerate(pairs):
            start = base + 30 * i
            ins(start, "cmp al, " + (hex(code) if code >= 10 else str(code)))
            ins(start + 2, f"jne {start + 30:#x}")
            ins(start + 4, f"push {bit:#x}")
            ins(start + 8, "call 0x72c050")

    events = {
        3: (0x730A2E, "OVEN"), 62: (0x730A9E, "GRILLED"), 56: (0x730AC6, "DROWNED"),
        10: (0x730E0E, "MOLOTOV"), 11: (0x730E2A, "EXPLOSION"),
        55: (0x730E52, "ELECTROCUTION"), 57: (0x730E6E, "PISTOL_WHIPPED"),
        24: (0x730F30, "BREAKABLE"),
    }
    for i, weapon in enumerate(("LEADPIPE", "TIREIRON", "BATON", "POOLCUE", "2X4")):
        for j, pose in enumerate(("STANDING", "KNEELING")):
            n = 2 * i + j
            events[29 + n] = (0x730B1A + 28 * n, f"{weapon}_{pose}")
    for i, pose in enumerate(("STANDING", "KNEELING") * 2):
        events[47 + i] = (0x730D4A + 28 * i, f"TOMMYGUN_{pose}")
    for bit, (at, suffix) in sorted(events.items()):
        found = []
        # The three category handlers have the same layout up to these calls.
        for delta, prefix in [(0, "G_"), (0x680, "I_"), (0xD00, "L_")]:
            site = at + delta
            if bit == 3:
                ins(site - 0x19, "shr ecx, 3")
            else:
                start = site - (0x1E if bit in (55, 56) else 0x12)
                ins(start, f"push {bit:#x}")
                ins(start + 4, "call 0x72c080")
            event_hash = exe.u32(site + 1)
            ins(site, f"push {event_hash:#x}")
            name = names[event_hash]
            if not delta and bit in (3, 10, 11):
                prefix = ""
            require(name, prefix + suffix + "_KILL", f"bit {bit} at {site:08X}")
            found.append(name)
        print(bit, *found)
    for at, name in [(0x733A60, "DISARMED_NPC"), (0x733A6C, "I_DISARMED"),
                     (0x733A78, "L_DISARMED")]:
        require(names[exe.u32(at + 1)], name, "bit 1")
    print("Disarming and direct flag writes: OK")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("score", type=Path)
    args = parser.parse_args()
    check(Exe(), score_names(args.score.read_bytes()))
