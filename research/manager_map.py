#!/usr/bin/env python3
"""Check direct pointer loads in the manager map on PC 1.0.789.0.

Run with EARS_GF2_DIR pointing to the game directory. Checks the address
pairs and the stores documented in game-bench.md §137. The meaning and
lifetime of each pointer still require separate evidence from the
consumer or the running game.
"""
from pathlib import Path
import re
import struct
import sys

from exe_xrefs import Exe

NOTE = Path(__file__).resolve().parents[1] / "docs/kb/engine/manager-map.md"


# Global pointer -> publish site/opcode, reset site/opcode. The ModR/M
# byte (where present) identifies the source register. Partial paths
# (e.g. failure to allocate) may contain additional stores.
EAX, ECX, EBX, ESI, EDI, ZERO = (bytes.fromhex(x) for x in ("a3", "890d", "891d", "8935", "893d", "c705"))
STORES = {
    0x01129820: (0x008D0F2E, EAX, 0x008D10B1, ZERO),
    0x011298AC: (0x007E90F8, EAX, 0x007E8FB6, EBX),
    0x01129938: (0x0090D43B, ECX, 0x0090CCEC, ZERO),
    0x01129940: (0x009B9B02, EAX, 0x009B9B83, ZERO),
    0x01129944: (0x0081E2FE, EAX, 0x0081E808, EDI),
    0x0112998C: (0x008DD775, ESI, 0x008DDA9D, ZERO),
    0x011299B8: (0x008F1882, EAX, 0x008F18D6, EDI),
    0x011299BC: (0x00839D4F, EAX, 0x00839E1F, ZERO),
    0x0112A554: (0x006AC7D5, ESI, 0x006AC9F2, ZERO),
    0x0112A55C: (0x007ED95B, ESI, 0x007EDBE0, ZERO),
    0x0112A590: (0x0084AC92, EAX, 0x0084ACCF, ZERO),
    0x0112A680: (0x0094B48B, EAX, 0x00949BF1, ZERO),
    0x0112A9CC: (0x00929CD1, EAX, 0x00920166, EBX),
    0x0112AF28: (0x0077B5D7, ESI, 0x0077B69F, ZERO),
    0x0112E2E8: (0x00920EC4, EAX, 0x0092100C, ZERO),
    0x01130050: (0x00920240, EAX, 0x00920335, ZERO),
    0x01130054: (0x00920289, EAX, 0x00920306, ZERO),
    0x0113D190: (0x00AC203E, ECX, 0x00AC33D4, EDI),
    0x01223378: (0x00401135, ESI, 0x004011B0, ZERO),
    0x01223380: (0x00486A12, EAX, 0x00486ABC, ZERO),
    0x01223398: (0x004CFB6B, EBX, 0x004CFC1F, EDI),
    0x012233A8: (0x004330CD, EDI, 0x00433251, ZERO),
    0x012233AC: (0x00478406, ESI, 0x004785C8, ZERO),
    0x012233B4: (0x0040F32A, EAX, 0x0040F87F, ZERO),
    0x012233F0: (0x00435A4C, EAX, 0x00435BD6, ZERO),
    0x01223418: (0x0043CD0B, EAX, 0x0043CF33, ZERO),
    0x01223474: (0x00468940, EAX, 0x00468978, ZERO),
    0x01223480: (0x0053EFD8, EAX, 0x0053F1CA, EBX),
    0x01223484: (0x00567EEA, EAX, 0x0056806B, ZERO),
    0x012234A4: (0x00602A0C, EAX, 0x00602D8E, ZERO),
    0x012234E4: (0x004BEDCD, EAX, 0x00567A7E, EDI),
}


def check_store(exe, slot, site, opcode):
    offset = site - exe.tb
    expected = opcode + struct.pack("<I", slot)
    if opcode == ZERO:
        expected += bytes(4)
    if offset < 0 or exe.code[offset:offset + len(expected)] != expected:
        raise ValueError(f"expected a store to 0x{slot:08X} at 0x{site:08X}")


def verify(exe, markdown):
    slots = set()
    for line in markdown.splitlines():
        if not line.startswith("|") or line.startswith(("| Адрес", "|---")):
            continue
        match = re.fullmatch(r"\| `(0x[0-9A-F]{8})` \| `(0x[0-9A-F]{8})` \| [^|]+ \| [^|]+ \|", line)
        if not match:
            raise ValueError(f"malformed row: {line}")
        slot, site = (int(s, 16) for s in match.groups())
        if slot in slots:
            raise ValueError(f"duplicate slot 0x{slot:08X}")
        slots.add(slot)
        offset = site - exe.tb
        ins = exe.code[offset:offset + 6] if offset >= 0 else b""
        address = struct.pack("<I", slot)
        # mov eax, moffs32 or mov r32, dword ptr [disp32] (Mod=00, R/M=101)
        if not (ins[:5] == b"\xA1" + address or
                (len(ins) == 6 and ins[0] == 0x8B and ins[1] & 0xC7 == 5 and ins[2:] == address)):
            raise ValueError(f"expected a load from 0x{slot:08X} at 0x{site:08X}")
    if not slots:
        raise ValueError("empty manager map")
    for slot, (publish, source, reset, cleared) in STORES.items():
        if slot not in slots:
            raise ValueError(f"missing slot 0x{slot:08X}")
        check_store(exe, slot, publish, source)
        check_store(exe, slot, reset, cleared)
    return len(slots)


if __name__ == "__main__":
    try:
        count = verify(Exe(), NOTE.read_text(encoding="utf-8"))
    except ValueError as error:
        sys.exit(str(error))
    print(f"{count} direct pointer loads and {2 * len(STORES)} stores verified")
